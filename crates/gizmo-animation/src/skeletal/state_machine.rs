//! Clip-driven finite state machine for skeletal animation, with cross-fade blending.
//!
//! This module holds the state/transition graph, the in-flight blend and the machine's clock:
//! [`AnimationStateMachine::advance`] moves the playhead, evaluates queued triggers and exit-time
//! transitions and finishes cross-fades. It never touches a skeleton. Posing is the driver's,
//! `gizmo_renderer::animation_state_machine_update_system`, which once per frame advances a
//! machine whose entity has a `Skeleton`, samples the clip (or the blended clips) and writes the
//! bone poses into it.
//!
//! A machine on an entity with **no** `Skeleton` is advanced all the same, by the engine's frame
//! clocks (`gizmo::systems::render::advance_frame_clocks`, which the windowed loop and the
//! headless one both run): game logic waits on it — a roll that ends when its clip does, a hit
//! that lands on the frame the swing reaches — and a headless test has no skeleton to give it.
//! Until 2026-12-20 such a machine was inert: its playhead never moved and its triggers were never
//! evaluated, so a game's animation-timed logic could not be tested without a GPU.
//!
//! The engine's frame driver runs it (in the game's and the editor's draw paths alike), after the
//! [`super::AnimationPlayer`] driver; an entity carrying both is a caller error.
//!
//! Nothing here validates the graph, and nothing panics. An unknown
//! [`AnimationStateMachine::current_state`] or an out-of-range [`AnimationState::clip_index`]
//! degrade to "this entity is not posed this frame", leaving the skeleton at its last pose. A
//! transition whose `to` names no known state behaves differently: the driver simply does not
//! start the blend, so the machine stays where it is and keeps animating the current state —
//! the transition is dead configuration, not a freeze. Either way a typo surfaces as a
//! character that does not move as intended rather than as an error. Each accessor documents
//! the exact fallback it takes.

use super::clip::AnimationClip;
use gizmo_math::Vec2;
use std::sync::Arc;

/// A single state in the animation state machine — names one clip, or blends several by a
/// parameter ([`blend`](Self::blend)).
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AnimationState {
    /// The key this state is addressed by: [`AnimationTransition::from`],
    /// [`AnimationTransition::to`] and [`AnimationStateMachine::current_state`] all hold this
    /// string.
    ///
    /// Resolved by exact string equality in a linear scan
    /// ([`AnimationStateMachine::find_state`]), so a duplicate name is not an error — the
    /// first state wins and the later one is simply unreachable. `"*"` carries no special
    /// meaning here; the wildcard exists only on [`AnimationTransition::from`].
    pub name: String,

    /// Index into [`AnimationStateMachine::clips`] of the clip this state plays.
    ///
    /// Never bounds-checked at construction. An out-of-range index makes the driver skip the
    /// entity for that frame — the skeleton keeps whatever pose it last had — and
    /// [`AnimationStateMachine::current_clip_duration`] falls back to 1.0 s.
    pub clip_index: usize,

    /// Whether the playhead wraps at the end of the clip (`rem_euclid` into `[0, duration)`)
    /// or clamps to `duration` and stops there.
    ///
    /// This also decides how long an exit-time transition stays armed. A looped state reports
    /// "clip finished" only on the frame it wraps; a non-looped state has its playhead pinned
    /// at `duration`, so it reports finished on *every* frame after the clip ends, until some
    /// transition moves it elsewhere.
    pub looped: bool,

    /// Playback rate as a dimensionless multiplier on the frame `dt` — `1.0` is the clip's
    /// authored rate, `2.0` plays a 2 s clip in 1 s of wall clock. Not a speed in metres per
    /// second.
    ///
    /// Negative values play the clip backwards; the driver normalizes with `rem_euclid`, so a
    /// looped state wraps around to the clip's end instead of sampling at a negative time.
    /// `0.0` freezes the playhead where it is.
    pub speed: f32,

    /// Several clips blended by one of the machine's parameters
    /// ([`AnimationStateMachine::set_parameter`]) in place of [`clip_index`](Self::clip_index): a
    /// walk and a run by how fast the character goes, eight directions of a strafe by where it
    /// heads. See [`BlendSpace`]. `None`: the state plays its one clip.
    #[serde(default)]
    pub blend: Option<BlendSpace>,
}

impl AnimationState {
    /// A state that plays clip `clip_index`, looping, at its authored rate.
    #[must_use]
    pub fn clip(name: &str, clip_index: usize) -> Self {
        Self {
            name: name.into(),
            clip_index,
            looped: true,
            speed: 1.0,
            blend: None,
        }
    }

    /// A state that blends clips by a parameter ([`BlendSpace`]), looping, at their authored rate.
    #[must_use]
    pub fn blended(name: &str, blend: BlendSpace) -> Self {
        Self {
            name: name.into(),
            clip_index: 0,
            looped: true,
            speed: 1.0,
            blend: Some(blend),
        }
    }

    /// The same state, holding its last frame instead of looping.
    #[must_use]
    pub fn once(mut self) -> Self {
        self.looped = false;
        self
    }

    /// The same state at `speed` times its authored rate.
    #[must_use]
    pub fn at_speed(mut self, speed: f32) -> Self {
        self.speed = speed;
        self
    }
}

/// **Clips placed at points of a parameter's space, blended by where the parameter is** — Godot's
/// `BlendSpace1D`/`BlendSpace2D`, Unity's blend trees.
///
/// Each [`BlendPoint`] puts a clip at a value of the parameter: a walk at 1.5 m/s and a run at
/// 4.6 m/s on a speed, or a forward, a back and two sideways steps on a direction. At any value the
/// clips nearest it are weighted by how close it is — between two points along a line, linearly;
/// past the last, all the last — with **gradient band** interpolation, which needs no triangulation
/// and takes points anywhere (one dimension is a space whose points all have `y = 0`).
///
/// **The clips keep step.** A blended state's playhead is a phase, 0 to 1 through the cycle, and
/// every clip is sampled at the same phase of its own length: a 1 s walk and a 0.7 s run at a half
/// blend put both feet down together, where sampling both at the same second would have one foot of
/// each down at once. The phase advances at the weighted average of the clips' lengths, so a
/// half-and-half cycle lasts halfway between the two.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BlendSpace {
    /// The machine parameter that places the blend ([`AnimationStateMachine::set_parameter`]).
    pub parameter: String,
    /// The clips and where each sits.
    pub points: Vec<BlendPoint>,
}

/// A clip at a point of a [`BlendSpace`].
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BlendPoint {
    /// Index into [`AnimationStateMachine::clips`].
    pub clip_index: usize,
    /// Where it sits: `[x, 0]` in one dimension.
    pub at: [f32; 2],
}

impl BlendSpace {
    /// A one-dimensional space: each clip at a value of `parameter`.
    #[must_use]
    pub fn one_d(parameter: &str, points: &[(usize, f32)]) -> Self {
        Self {
            parameter: parameter.into(),
            points: points
                .iter()
                .map(|&(clip_index, x)| BlendPoint {
                    clip_index,
                    at: [x, 0.0],
                })
                .collect(),
        }
    }

    /// A two-dimensional space: each clip at a point of `parameter`.
    #[must_use]
    pub fn two_d(parameter: &str, points: &[(usize, [f32; 2])]) -> Self {
        Self {
            parameter: parameter.into(),
            points: points
                .iter()
                .map(|&(clip_index, at)| BlendPoint { clip_index, at })
                .collect(),
        }
    }

    /// Each point's weight at `at`, in the order of [`points`](Self::points), summing to 1 (empty
    /// for a space with no point). Gradient band: a point's weight is the least, over every other
    /// point, of how far `at` still is from crossing over to it — at a point, that point alone;
    /// along the line between two, linear; beyond the outermost, the outermost.
    #[must_use]
    pub fn weights(&self, at: [f32; 2]) -> Vec<f32> {
        let n = self.points.len();
        if n <= 1 {
            return vec![1.0; n];
        }
        let p = Vec2::from(at);
        let mut weights: Vec<f32> = (0..n)
            .map(|i| {
                let pi = Vec2::from(self.points[i].at);
                let mut least = f32::INFINITY;
                for (j, other) in self.points.iter().enumerate() {
                    let d = Vec2::from(other.at) - pi;
                    let length_squared = d.length_squared();
                    if j == i || length_squared <= 1.0e-12 {
                        continue;
                    }
                    least = least.min(1.0 - (p - pi).dot(d) / length_squared);
                }
                if least.is_finite() {
                    least.max(0.0)
                } else {
                    1.0
                }
            })
            .collect();
        let total: f32 = weights.iter().sum();
        if total > 1.0e-6 {
            for w in &mut weights {
                *w /= total;
            }
        } else {
            // Every point at the same place: the first speaks for them.
            weights
                .iter_mut()
                .enumerate()
                .for_each(|(i, w)| *w = if i == 0 { 1.0 } else { 0.0 });
        }
        weights
    }
}

/// A directed transition between two named states.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AnimationTransition {
    /// Source state name (`"*"` matches any state).
    pub from: String,
    /// Destination state name.
    pub to: String,
    /// Cross-fade duration in seconds.
    pub blend_duration: f32,
    /// Optional trigger string that activates this transition.
    /// If `None` the transition fires automatically when the source clip ends
    /// (only meaningful when `has_exit_time` is `true`).
    pub trigger: Option<String>,
    /// When `true` the transition may only start once the source clip has
    /// finished at least one full play-through.
    pub has_exit_time: bool,
}

/// Per-entity state tracked while a cross-fade blend is in progress.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ActiveBlend {
    /// The outgoing state, sampled at the frozen [`from_time`](Self::from_time) — a clip or a
    /// blend space alike ([`AnimationStateMachine::state_clips`]). An unknown state contributes
    /// nothing, and the incoming one is drawn alone.
    pub from_state: String,

    /// Time into the source state at the moment the blend started (its phase, for a blended one).
    ///
    /// **Never advanced** while the blend runs: the outgoing clip is a still frame that the
    /// incoming one fades over. That is why there is no `from_speed` counterpart to
    /// [`to_speed`](Self::to_speed).
    pub from_time: f32,
    /// Time into the destination state (advances each frame; its phase, for a blended one).
    pub to_time: f32,
    /// Seconds elapsed since blend began.
    pub elapsed: f32,

    /// Cross-fade length in seconds, copied from [`AnimationTransition::blend_duration`].
    ///
    /// [`elapsed`](Self::elapsed) accumulates the raw frame `dt`, never scaled by any state's
    /// `speed`, so a blend always takes this many seconds of wall clock however fast the clips
    /// themselves play. `<= 0.0` makes [`alpha`](Self::alpha) return `1.0` straight away, so
    /// the transition completes on the frame it starts — an instant snap with no visible
    /// cross-fade.
    pub duration: f32,

    /// Name of the state being blended into; moved into
    /// [`AnimationStateMachine::current_state`] once [`alpha`](Self::alpha) reaches `1.0`.
    ///
    /// Because that switch happens only at the end, the machine reports the *outgoing* state
    /// for the whole cross-fade — [`AnimationStateMachine::current_state`],
    /// [`current_speed`](AnimationStateMachine::current_speed) and
    /// [`is_current_looped`](AnimationStateMachine::is_current_looped) all still describe
    /// where you came from.
    pub to_state: String,

    /// Copy of the destination [`AnimationState::looped`], used to normalize
    /// [`to_time`](Self::to_time) while the blend is running — before
    /// [`AnimationStateMachine::current_state`] has switched over.
    ///
    /// Snapshotted rather than re-resolved each frame, so editing or removing the destination
    /// state mid-blend cannot change how the incoming clip is sampled.
    pub to_looped: bool,

    /// Copy of the destination [`AnimationState::speed`]; multiplies the frame `dt` when
    /// advancing [`to_time`](Self::to_time), so the incoming clip already runs at its own rate
    /// while it fades in. Snapshotted for the same reason as [`to_looped`](Self::to_looped).
    pub to_speed: f32,
}

impl ActiveBlend {
    /// Blend weight: 0.0 = fully source, 1.0 = fully destination.
    #[inline]
    pub fn alpha(&self) -> f32 {
        if self.duration <= 0.0 {
            1.0
        } else {
            (self.elapsed / self.duration).clamp(0.0, 1.0)
        }
    }
}

/// ECS component — full animation state machine with cross-fade blending.
///
/// # Usage
/// ```
/// use std::sync::Arc;
/// use gizmo_animation::skeletal::{
///     AnimationClip, AnimationState, AnimationStateMachine, AnimationTransition,
/// };
/// # fn clip(name: &str, duration: f32) -> AnimationClip {
/// #     AnimationClip {
/// #         name: name.into(),
/// #         duration,
/// #         translations: Vec::new(),
/// #         rotations: Vec::new(),
/// #         scales: Vec::new(),
/// #         markers: Vec::new(),
/// #     }
/// # }
/// # let clips: Arc<[AnimationClip]> =
/// #     Arc::from(vec![clip("idle", 1.0), clip("run", 0.8), clip("jump", 0.6)]);
/// let mut fsm = AnimationStateMachine::new(
///     "idle",
///     clips,
///     vec![
///         AnimationState::clip("idle", 0),
///         AnimationState::clip("run", 1).at_speed(1.2),
///         AnimationState::clip("jump", 2).once(),
///     ],
///     vec![
///         AnimationTransition { from: "idle".into(), to: "run".into(),  blend_duration: 0.2, trigger: Some("run".into()),  has_exit_time: false },
///         AnimationTransition { from: "run".into(),  to: "idle".into(), blend_duration: 0.3, trigger: Some("stop".into()), has_exit_time: false },
///         AnimationTransition { from: "*".into(),    to: "jump".into(), blend_duration: 0.1, trigger: Some("jump".into()), has_exit_time: false },
///     ],
/// );
/// fsm.trigger("run");
///
/// // Queued, not applied: only the driver moves the machine, so the state, the
/// // (absent) cross-fade and the playhead are all still where `new` left them.
/// assert_eq!(fsm.current_state, "idle");
/// assert!(fsm.active_blend.is_none());
/// assert_eq!(fsm.current_time, 0.0);
/// assert_eq!(fsm.drain_triggers(), ["run"]);
///
/// // What the driver will do with that trigger — first matching rule, in order.
/// assert_eq!(
///     fsm.find_transition("idle", Some("run"), false).map(|t| t.to.as_str()),
///     Some("run")
/// );
/// ```
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct AnimationStateMachine {
    /// The clip pool every [`AnimationState::clip_index`] indexes into.
    ///
    /// Shared behind an `Arc` because keyframe data is large and one rig's clips are normally
    /// used by every entity playing that rig: cloning this component (which the ECS does)
    /// copies a refcount, not the animation data. An empty pool makes the driver skip the
    /// entity entirely — the playhead does not even advance.
    ///
    /// Not saved with a scene: the clips are the model's data, given back by what made the
    /// machine's model — for a glTF model, `gizmo_renderer::gltf_model::resolve_gltf_models`, from
    /// the file (with the scene's clip edits, if it has some), as for an `AnimationPlayer`.
    /// Everything else here — the graph, the state, the playhead, a blend in flight, triggers not
    /// yet read — is saved.
    #[serde(skip)]
    pub clips: Arc<[AnimationClip]>,

    /// Every state the machine can occupy.
    ///
    /// Resolved by name, never by position, so the order here is free — but two states sharing
    /// a name leave the later one unreachable. An empty list makes the driver skip the entity
    /// entirely.
    pub states: Vec<AnimationState>,

    /// Candidate transitions, **in priority order**: [`find_transition`](Self::find_transition)
    /// returns the first match.
    ///
    /// Shadowing is per query, not global — a rule can only hide later rules that answer the
    /// *same* query (see [`find_transition`](Self::find_transition) for the two query modes),
    /// so an early `from: "*"` rule pre-empts only the rules carrying the same trigger, or,
    /// for a triggerless exit-time rule, the other exit-time rules. Where two rules do compete
    /// like that, list the specific one first.
    pub transitions: Vec<AnimationTransition>,

    /// Name of the state currently driving the pose.
    ///
    /// During a cross-fade this still names the *outgoing* state; it is replaced by
    /// [`ActiveBlend::to_state`] only once the blend completes. If it matches no entry in
    /// [`states`](Self::states) nothing panics — every accessor falls back (see each one) and
    /// the driver leaves the skeleton at its previous pose.
    pub current_state: String,

    /// Playhead in seconds into the current state's clip.
    ///
    /// The driver advances it by `dt` scaled by the state's [`speed`](AnimationState::speed),
    /// then normalizes: wrapped into `[0, duration)` for a looped state, clamped to
    /// `[0, duration]` otherwise. Starting
    /// a cross-fade does **not** reset it — it is captured into [`ActiveBlend::from_time`] and
    /// later overwritten with [`ActiveBlend::to_time`], so when the blend ends the incoming
    /// clip's playhead carries over instead of snapping back to zero.
    pub current_time: f32,

    /// The in-flight cross-fade, or `None` when a single clip is driving the pose.
    ///
    /// While this is `Some` the machine is **uninterruptible**: the driver evaluates no
    /// transitions at all, and the triggers it drained that frame are discarded rather than
    /// held over. A long [`AnimationTransition::blend_duration`] therefore swallows player
    /// input for its whole length, which is why gameplay-driven blends are usually kept to
    /// 0.1–0.3 s.
    pub active_blend: Option<ActiveBlend>,

    /// Triggers queued by [`trigger`](Self::trigger) since the last update, in call order.
    /// Neither merged nor de-duplicated — [`drain_triggers`](Self::drain_triggers) empties the
    /// whole batch once per update.
    #[serde(default)]
    pending_triggers: Vec<String>,
    /// The values the blend spaces read, by name ([`set_parameter`](Self::set_parameter)); one not
    /// set reads `[0, 0]`.
    #[serde(default)]
    parameters: Vec<(String, [f32; 2])>,
    /// How often its skeleton is posed: by how big it is drawn, by default
    /// ([`AnimationUpdate`](super::AnimationUpdate)). Transitions and the playhead advance whatever it says.
    #[serde(default)]
    pub update: super::AnimationUpdate,
    /// The clip markers the last [`advance`](Self::advance) passed ([`passed_markers`](Self::passed_markers)).
    #[serde(skip)]
    passed: Vec<String>,
}

impl AnimationStateMachine {
    /// Builds a machine parked in `initial_state`, playhead at 0, no blend in progress — so
    /// the initial state pops in on the first frame without a cross-fade.
    ///
    /// Nothing is validated. `initial_state` need not name an entry in `states`, `states` may
    /// reference clip indices outside `clips`, and `transitions` may point at states that do
    /// not exist. The first two degrade to "this entity is not posed this frame" at update
    /// time; a transition into an unknown state is skipped instead, leaving the machine in
    /// the state it was already playing. Nothing fails here, which keeps data-authored graphs
    /// from aborting a load but also means a typo'd name shows up as a character that does
    /// not move as intended. The counts are logged at `debug` level on construction to make
    /// that diagnosable.
    pub fn new(
        initial_state: &str,
        clips: Arc<[AnimationClip]>,
        states: Vec<AnimationState>,
        transitions: Vec<AnimationTransition>,
    ) -> Self {
        tracing::debug!(
            initial = %initial_state,
            states = states.len(),
            transitions = transitions.len(),
            clips = clips.len(),
            "[Animation] state machine created"
        );
        Self {
            clips,
            states,
            transitions,
            current_state: initial_state.to_string(),
            current_time: 0.0,
            active_blend: None,
            pending_triggers: Vec::new(),
            parameters: Vec::new(),
            update: super::AnimationUpdate::default(),
            passed: Vec::new(),
        }
    }

    /// The [markers](super::AnimationClip::markers) the playhead passed in the last
    /// [`advance`](Self::advance) — one frame's worth, replaced by the next — by name, in the
    /// order they were met: the current state's clip, then, during a cross-fade, the incoming
    /// one's (both are playing). A blended state reports the markers of the clip that weighs most.
    /// A marker at a one-shot clip's very end is passed when the playhead gets there; a looped
    /// clip's are passed every round. A game reads them after the frame's animation step, so the
    /// moment a stone leaves the hand is the clip's, not a number copied out of it.
    #[must_use]
    pub fn passed_markers(&self) -> &[String] {
        &self.passed
    }

    /// The markers `state` passes going from `from` to `to` on its playhead (seconds, or a
    /// blended state's phase), going round when `looped` and the playhead came back past `from`.
    fn markers_of(&self, state: &str, from: f32, to: f32, rate: f32) -> Vec<String> {
        let Some(state) = self.find_state(state) else {
            return Vec::new();
        };
        let (clip, scale) = match &state.blend {
            None => (state.clip_index, 1.0),
            Some(_) => match self
                .state_clips(state, to)
                .into_iter()
                .max_by(|a, b| a.2.total_cmp(&b.2))
            {
                Some((clip, _, _)) => (clip, self.clips.get(clip).map_or(0.0, |c| c.duration)),
                None => return Vec::new(),
            },
        };
        let Some(clip) = self.clips.get(clip) else {
            return Vec::new();
        };
        if clip.markers.is_empty() {
            return Vec::new();
        }
        let wrapped = state.looped && ((rate > 0.0 && to < from) || (rate < 0.0 && to > from));
        clip.markers_between(from * scale, to * scale, clip.duration, wrapped)
            .into_iter()
            .map(|m| m.name.clone())
            .collect()
    }

    /// Queue a trigger to be evaluated on the next
    /// `gizmo_renderer::animation_state_machine_update_system` pass.
    ///
    /// Queued, not applied — nothing changes until the driver runs, and the queue is lossier
    /// than a mailbox in two ways worth knowing:
    ///
    /// - Only the **first** queued trigger that matches a transition is taken; the rest of the
    ///   batch is drained and dropped along with it, so queuing `"jump"` and `"run"` in one
    ///   frame never fires both.
    /// - Triggers queued while a cross-fade is running are drained and **discarded**, because
    ///   the driver evaluates no transitions mid-blend. Re-queue on a later frame if the input
    ///   must not be lost.
    pub fn trigger(&mut self, name: &str) {
        tracing::debug!(
            trigger = %name,
            current = %self.current_state,
            "[Animation] FSM trigger queued"
        );
        self.pending_triggers.push(name.to_string());
    }

    /// Drain and return all pending triggers (consumed by the update system).
    pub fn drain_triggers(&mut self) -> Vec<String> {
        // Called every frame by the update system; only speak up when there is
        // actually something to drain to keep the per-frame path quiet.
        if !self.pending_triggers.is_empty() {
            tracing::trace!(
                count = self.pending_triggers.len(),
                current = %self.current_state,
                "[Animation] draining FSM triggers"
            );
        }
        std::mem::take(&mut self.pending_triggers)
    }

    /// Sets a one-dimensional parameter the blend spaces read — a speed, a lean.
    pub fn set_parameter(&mut self, name: &str, value: f32) {
        self.set_parameter_2d(name, [value, 0.0]);
    }

    /// Sets a two-dimensional parameter the blend spaces read — a direction of travel.
    pub fn set_parameter_2d(&mut self, name: &str, value: [f32; 2]) {
        match self.parameters.iter_mut().find(|(n, _)| n == name) {
            Some((_, v)) => *v = value,
            None => self.parameters.push((name.to_string(), value)),
        }
    }

    /// A parameter's value; `[0, 0]` for one never set.
    #[must_use]
    pub fn parameter(&self, name: &str) -> [f32; 2] {
        self.parameters
            .iter()
            .find(|(n, _)| n == name)
            .map_or([0.0; 2], |(_, v)| *v)
    }

    /// The clips `state` plays at `time` — `(clip index, time into that clip, weight)`, the weights
    /// summing to 1: its one clip at `time`, or each clip of its blend space at the phase `time`
    /// of its own length, weighted by where the space's parameter is now. Points whose clip is
    /// missing, and weights of nothing, are left out.
    #[must_use]
    pub fn state_clips(&self, state: &AnimationState, time: f32) -> Vec<(usize, f32, f32)> {
        match &state.blend {
            None => match self.clips.get(state.clip_index) {
                Some(_) => vec![(state.clip_index, time, 1.0)],
                None => Vec::new(),
            },
            Some(space) => space
                .points
                .iter()
                .zip(space.weights(self.parameter(&space.parameter)))
                .filter(|(_, w)| *w > 1.0e-4)
                .filter_map(|(point, w)| {
                    self.clips
                        .get(point.clip_index)
                        .map(|clip| (point.clip_index, time * clip.duration, w))
                })
                .collect(),
        }
    }

    /// How long `state`'s playhead runs before it wraps or stops: its clip's length (1.0 s when the
    /// clip is missing), or 1 — a whole cycle of phase — for a blended state.
    #[must_use]
    pub fn state_duration(&self, state: &AnimationState) -> f32 {
        match &state.blend {
            Some(_) => 1.0,
            None => self.clips.get(state.clip_index).map_or(1.0, |c| c.duration),
        }
    }

    /// How fast `state`'s playhead moves per second of `dt` at playback rate `speed`: `speed` for a
    /// clip; for a blended state, `speed` over the weighted average of its clips' lengths, so the
    /// phase goes round once in the time the blended cycle takes.
    #[must_use]
    pub fn state_rate(&self, state: &AnimationState, speed: f32) -> f32 {
        match &state.blend {
            None => speed,
            Some(_) => {
                let cycle: f32 = self
                    .state_clips(state, 0.0)
                    .iter()
                    .map(|&(clip, _, w)| self.clips.get(clip).map_or(0.0, |c| c.duration) * w)
                    .sum();
                if cycle > 1.0e-6 {
                    speed / cycle
                } else {
                    0.0
                }
            }
        }
    }

    // ── helpers ──────────────────────────────────────────────────────────────

    /// Looks a state up by exact name — linear scan over [`states`](Self::states), first match
    /// wins.
    ///
    /// `"*"` is *not* interpreted here: the wildcard is only meaningful as an
    /// [`AnimationTransition::from`], so a state literally named `"*"` is just an ordinary
    /// state. `None` means "unknown state", which every caller treats as a fallback condition
    /// rather than an error — it is what a typo in [`current_state`](Self::current_state) or
    /// in a transition's `to` looks like from here.
    pub fn find_state(&self, name: &str) -> Option<&AnimationState> {
        self.states.iter().find(|s| s.name == name)
    }

    /// Index into [`clips`](Self::clips) of the clip the current state plays, or `None` when
    /// [`current_state`](Self::current_state) names no known state — in which case the driver
    /// skips posing the entity and the skeleton holds its last pose.
    ///
    /// Reports the *outgoing* clip for the whole of a cross-fade; the incoming state is
    /// [`ActiveBlend::to_state`]. For a blended state, the clip that weighs most where its
    /// parameter is now.
    pub fn current_clip_index(&self) -> Option<usize> {
        let state = self.find_state(&self.current_state)?;
        match &state.blend {
            None => Some(state.clip_index),
            // The clip weighing most where the parameter is now.
            Some(_) => self
                .state_clips(state, self.current_time)
                .into_iter()
                .max_by(|a, b| a.2.total_cmp(&b.2))
                .map(|(clip, _, _)| clip),
        }
    }

    /// Length of the current state's clip, in seconds.
    ///
    /// Falls back to **1.0 s** when the state or the clip is missing. That the fallback is
    /// non-zero is load-bearing: the driver detects clip completion with
    /// `current_time >= duration` and normalizes the playhead against the same value, so a
    /// `0.0` here would report the clip finished on every single frame.
    ///
    /// This is the clip's authored length and is unaffected by [`AnimationState::speed`] — at
    /// speed `2.0` a clip reporting 2.0 s here is done after 1 s of wall clock. For a blended state
    /// it is 1: its playhead is a phase ([`BlendSpace`]).
    pub fn current_clip_duration(&self) -> f32 {
        self.find_state(&self.current_state)
            .map_or(1.0, |s| self.state_duration(s))
    }

    /// Playback rate of the current state: a dimensionless multiplier on the frame `dt`, not a
    /// speed in units per second. Negative values play the clip backwards.
    ///
    /// Falls back to `1.0` for an unknown state, so a mis-named state still advances time at
    /// the normal rate instead of freezing. Reports the *outgoing* state's rate during a
    /// cross-fade — the incoming clip is advanced with [`ActiveBlend::to_speed`].
    pub fn current_speed(&self) -> f32 {
        self.find_state(&self.current_state)
            .map(|s| s.speed)
            .unwrap_or(1.0)
    }

    /// Whether the current state's clip wraps at its end instead of clamping there.
    ///
    /// Falls back to **`true`** for an unknown state, which is the safe direction: the playhead
    /// keeps wrapping inside the 1.0 s fallback duration instead of pinning at the end, where
    /// `current_time >= duration` would hold on every subsequent frame and re-arm any wildcard
    /// exit-time transition, frame after frame.
    pub fn is_current_looped(&self) -> bool {
        self.find_state(&self.current_state)
            .map(|s| s.looped)
            .unwrap_or(true)
    }

    /// One frame of the machine's clock, `dt` seconds of it: the playhead moves at the current
    /// state's rate (normalized: wrapped for a looped state, clamped otherwise), a cross-fade in
    /// flight moves on, the triggers queued since the last step are drained and the first one a
    /// transition answers starts a fade — or, with none, an exit-time transition when the clip has
    /// just finished — and a fade that has reached its end hands the machine to its state.
    ///
    /// `None`, and nothing moves, when the machine has no clips or no states. Otherwise what
    /// posing this frame needs to know ([`MachineStep`]). Both drivers call this, the one that
    /// poses a skeleton and the frame clocks that move a machine without one, so the two cannot
    /// drift apart.
    pub fn advance(&mut self, dt: f32) -> Option<MachineStep> {
        if self.clips.is_empty() || self.states.is_empty() {
            self.passed.clear();
            return None;
        }
        let before = self.current_time;
        let fading = self.active_blend.is_some();
        let state_before = self.current_state.clone();

        // A clip's seconds, or a blended state's phase at the pace of its blended cycle.
        let rate = self
            .find_state(&self.current_state)
            .map_or(self.current_speed(), |s| self.state_rate(s, s.speed));
        self.current_time += dt * rate;

        let duration = self.current_clip_duration();
        let looped = self.is_current_looped();
        // Completion is taken BEFORE normalization wraps the time back into range, so exit-time
        // transitions still fire on the frame the clip finishes.
        let clip_finished = self.current_time >= duration;
        self.current_time = normalize_time(self.current_time, duration, looped);
        // Went round this frame, outside a fade: root motion runs on through the state's end and start.
        let wrapped = !fading
            && looped
            && ((rate > 0.0 && self.current_time < before)
                || (rate < 0.0 && self.current_time > before));

        let to = self
            .active_blend
            .as_ref()
            .map(|blend| match self.find_state(&blend.to_state) {
                Some(to) => (self.state_rate(to, blend.to_speed), self.state_duration(to)),
                None => (blend.to_speed, 1.0),
            });
        let mut passed = self.markers_of(&state_before, before, self.current_time, rate);
        let mut incoming = None;
        if let (Some((to_rate, to_duration)), Some(blend)) = (to, self.active_blend.as_mut()) {
            blend.elapsed += dt;
            let from = blend.to_time;
            blend.to_time =
                normalize_time(blend.to_time + dt * to_rate, to_duration, blend.to_looped);
            incoming = Some((blend.to_state.clone(), from, blend.to_time, to_rate));
        }
        if let Some((state, from, to, rate)) = incoming {
            passed.extend(self.markers_of(&state, from, to, rate));
        }
        self.passed = passed;

        // Only a machine not already fading starts a fade; the triggers are drained either way.
        let triggers = self.drain_triggers();
        if self.active_blend.is_none() {
            let current = self.current_state.clone();
            let chosen = triggers
                .iter()
                .find_map(|t| self.find_transition(&current, Some(t), clip_finished))
                .or_else(|| {
                    clip_finished
                        .then(|| self.find_transition(&current, None, true))
                        .flatten()
                })
                .map(|tr| (tr.to.clone(), tr.blend_duration));
            if let Some((to_state, duration)) = chosen {
                if let Some(to) = self.find_state(&to_state) {
                    self.active_blend = Some(ActiveBlend {
                        from_state: current,
                        from_time: self.current_time,
                        to_time: 0.0,
                        elapsed: 0.0,
                        duration,
                        to_looped: to.looped,
                        to_speed: to.speed,
                        to_state,
                    });
                }
            }
        }

        if self.active_blend.as_ref().is_some_and(|b| b.alpha() >= 1.0) {
            let blend = self.active_blend.take().expect("checked just above");
            self.current_state = blend.to_state;
            self.current_time = blend.to_time;
        }
        Some(MachineStep {
            rate,
            duration,
            wrapped,
        })
    }

    /// Puts the machine in `state`, `time` seconds into it (a blended state's phase), by the game's
    /// clock rather than its own: for a game whose rules already say what a character is doing and
    /// since when. Call it every frame; nothing is queued and nothing accumulates.
    ///
    /// A new state is faded into over `fade` seconds, from whichever state was most of the pose — even
    /// when a fade is in flight, which a [trigger](Self::trigger) waits out. With a `time` of `None` a
    /// state runs on its own (a walk); one that is given its time should have a
    /// [`speed`](AnimationState::speed) of 0, or the frame adds its own `dt` to it. An unknown state
    /// changes nothing.
    ///
    /// **Why it exists.** A trigger is a moment, and a moment cannot be taken back or arrive late: in
    /// a game that rolls back, a punch corrected away went on being thrown, and one that a correction
    /// brought eight ticks late began at its beginning.
    pub fn follow(&mut self, state: &str, time: Option<f32>, fade: f32) {
        let Some(to) = self.find_state(state) else {
            return;
        };
        let (looped, speed, duration) = (to.looped, to.speed, self.state_duration(to));
        let heading = match &self.active_blend {
            Some(blend) => &blend.to_state,
            None => &self.current_state,
        };
        if heading != state {
            if let Some(blend) = self.active_blend.take_if(|b| b.alpha() >= 0.5) {
                self.current_state = blend.to_state;
                self.current_time = blend.to_time;
            }
            self.active_blend = None;
            if fade <= 0.0 {
                self.current_state = state.to_string();
                self.current_time = 0.0;
            } else if self.current_state != state {
                self.active_blend = Some(ActiveBlend {
                    from_state: self.current_state.clone(),
                    from_time: self.current_time,
                    to_time: 0.0,
                    elapsed: 0.0,
                    duration: fade,
                    to_state: state.to_string(),
                    to_looped: looped,
                    to_speed: speed,
                });
            }
        }
        if let Some(time) = time {
            let time = normalize_time(time, duration, looped);
            match self.active_blend.as_mut() {
                Some(blend) => blend.to_time = time,
                None => self.current_time = time,
            }
        }
    }

    /// First transition that matches, scanning [`transitions`](Self::transitions) in order —
    /// declaration order *is* priority order.
    ///
    /// `from` is matched literally or by the `"*"` wildcard. The two query modes are
    /// deliberately disjoint:
    ///
    /// - **Trigger query** (`trigger` is `Some`) — only a transition carrying exactly that
    ///   trigger string can match. `clip_finished` is ignored, so a trigger fires mid-clip.
    /// - **Exit-time query** (`trigger` is `None`) — only a transition with no trigger *and*
    ///   `has_exit_time` can match, and only when `clip_finished` is `true`.
    ///
    /// Keeping them disjoint is a bug fix, not an accident. An auto transition listed *before*
    /// a trigger transition used to satisfy a specific trigger query on the frame the source
    /// clip happened to end, silently swallowing the player's input and jumping to the wrong
    /// state on clip-boundary frames (regression test
    /// `specific_trigger_not_hijacked_by_exit_time_transition`).
    ///
    /// Corollary worth knowing when authoring a graph: a transition with `trigger: None` and
    /// `has_exit_time: false` can satisfy neither query — it is dead configuration.
    pub fn find_transition(
        &self,
        from: &str,
        trigger: Option<&str>,
        clip_finished: bool,
    ) -> Option<&AnimationTransition> {
        self.transitions.iter().find(|tr| {
            // Source must match current state or wildcard
            let from_matches = tr.from == from || tr.from == "*";
            if !from_matches {
                return false;
            }

            // Trigger-based transition
            if let Some(ref req) = tr.trigger {
                if let Some(t) = trigger {
                    return t == req;
                }
                return false;
            }
            // Auto / exit-time transition (this transition has no trigger).
            // Only consider it on an exit-time query (caller passed no trigger);
            // a *specific* trigger query must never be satisfied by an unrelated
            // auto-transition just because the clip happens to have finished
            // (that would silently swallow the player's input and jump to the
            // wrong state on clip-boundary frames).
            if trigger.is_none() && tr.has_exit_time {
                clip_finished
            } else {
                false
            }
        })
    }
}

/// What one [`AnimationStateMachine::advance`] did, for the driver that poses the skeleton after it.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct MachineStep {
    /// The rate the playhead moved at this frame: the state's clip seconds (or, for a blended
    /// state, its phase) per second of `dt`. Negative plays backwards.
    pub rate: f32,
    /// The length the playhead was normalized against — the state's at the start of the step.
    pub duration: f32,
    /// The playhead went round its looped state this frame, outside a fade.
    pub wrapped: bool,
}

/// A playhead brought back into its state: wrapped into `[0, duration)` for a looped one, clamped
/// to `[0, duration]` otherwise.
fn normalize_time(time: f32, duration: f32, looped: bool) -> f32 {
    if looped && duration > 0.0 {
        time.rem_euclid(duration)
    } else {
        time.clamp(0.0, duration.max(0.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn machine(transitions: Vec<AnimationTransition>) -> AnimationStateMachine {
        AnimationStateMachine::new(
            "run",
            Arc::from(Vec::<AnimationClip>::new()),
            vec![],
            transitions,
        )
    }

    fn tr(from: &str, to: &str, trigger: Option<&str>, exit: bool) -> AnimationTransition {
        AnimationTransition {
            from: from.into(),
            to: to.into(),
            blend_duration: 0.1,
            trigger: trigger.map(Into::into),
            has_exit_time: exit,
        }
    }

    #[test]
    fn specific_trigger_not_hijacked_by_exit_time_transition() {
        // An auto (exit-time) transition ordered BEFORE the trigger transition
        // must not satisfy a specific trigger query on the frame the clip ends —
        // otherwise the "jump" input is swallowed and the FSM goes to idle.
        let m = machine(vec![
            tr("run", "idle", None, true),          // auto-return when run finishes
            tr("run", "jump", Some("jump"), false), // jump on trigger
        ]);
        let hit = m
            .find_transition("run", Some("jump"), true)
            .expect("jump trigger must resolve");
        assert_eq!(
            hit.to, "jump",
            "specific trigger must win over an unrelated exit-time transition"
        );
    }

    /// Driven by the game's clock: the pose is where it says, whichever way that goes; a fade starts
    /// from the state that was most of the pose, and one in flight does not hold the next up.
    #[test]
    fn a_followed_machine_is_where_the_game_says() {
        let clip = |name: &str| AnimationClip {
            name: name.into(),
            duration: 2.0,
            translations: Vec::new(),
            rotations: Vec::new(),
            scales: Vec::new(),
            markers: Default::default(),
        };
        let held = |name: &str, i| AnimationState::clip(name, i).once().at_speed(0.0);
        let mut m = AnimationStateMachine::new(
            "idle",
            Arc::from(vec![clip("idle"), clip("punch"), clip("hurt")]),
            vec![
                AnimationState::clip("idle", 0),
                held("punch", 1),
                held("hurt", 2),
            ],
            vec![],
        );
        m.advance(0.5);
        m.follow("punch", Some(0.3), 0.1);
        m.advance(0.02);
        let b = m.active_blend.clone().expect("fading into the punch");
        assert_eq!((b.from_state.as_str(), b.from_time), ("idle", 0.5));
        assert_eq!((b.to_state.as_str(), b.to_time), ("punch", 0.3));
        // Corrected away while the fade had hardly begun: back to what it was, and it runs on.
        m.follow("idle", None, 0.1);
        assert!(m.active_blend.is_none());
        assert_eq!(
            (m.current_state.as_str(), m.current_time),
            ("idle", 0.5 + 0.02)
        );
        // Struck in the middle of a punch: from the punch, at once.
        m.follow("punch", Some(0.4), 0.1);
        m.advance(0.06);
        m.follow("hurt", Some(0.0), 0.1);
        let b = m.active_blend.clone().expect("fading into the blow");
        assert_eq!((b.from_state.as_str(), b.from_time), ("punch", 0.4));
        // The fade done, time goes where it is told, backwards too, and stops at the clip's end.
        for t in [0.5, 1.5, 0.2, 9.0] {
            m.follow("hurt", Some(t), 0.1);
            m.advance(0.06);
        }
        assert_eq!((m.current_state.as_str(), m.current_time), ("hurt", 2.0));
        m.follow("no such state", Some(0.0), 0.1);
        assert_eq!(m.current_state, "hurt");
    }

    #[test]
    fn exit_time_query_still_matches_auto_transition() {
        let m = machine(vec![tr("run", "idle", None, true)]);
        assert_eq!(
            m.find_transition("run", None, true).map(|t| t.to.as_str()),
            Some("idle"),
            "exit-time query fires the auto transition when the clip finished"
        );
        assert!(
            m.find_transition("run", None, false).is_none(),
            "auto transition must not fire before the clip finishes"
        );
    }

    #[test]
    fn trigger_transitions_ignore_clip_finished_and_unknown_triggers() {
        let m = machine(vec![tr("run", "jump", Some("jump"), false)]);
        // A trigger transition never fires on a bare exit-time query...
        assert!(m.find_transition("run", None, true).is_none());
        // ...nor for a non-matching trigger.
        assert!(m.find_transition("run", Some("crouch"), true).is_none());
        // ...and matches its own trigger regardless of clip_finished.
        assert_eq!(
            m.find_transition("run", Some("jump"), false)
                .map(|t| t.to.as_str()),
            Some("jump")
        );
    }

    #[test]
    fn wildcard_source_matches_any_state() {
        let m = machine(vec![tr("*", "jump", Some("jump"), false)]);
        assert_eq!(
            m.find_transition("anything", Some("jump"), false)
                .map(|t| t.to.as_str()),
            Some("jump")
        );
    }

    // ── Cross-fade blend weight ────────────────────────────────────────

    fn active_blend(elapsed: f32, duration: f32) -> ActiveBlend {
        ActiveBlend {
            from_state: "idle".into(),
            from_time: 0.0,
            to_time: 0.0,
            elapsed,
            duration,
            to_state: "run".into(),
            to_looped: true,
            to_speed: 1.0,
        }
    }

    #[test]
    fn active_blend_alpha_ramps_and_clamps() {
        assert_eq!(
            active_blend(0.0, 0.4).alpha(),
            0.0,
            "start fully on the source"
        );
        assert!(
            (active_blend(0.2, 0.4).alpha() - 0.5).abs() < 1e-6,
            "linear ramp midpoint"
        );
        assert_eq!(
            active_blend(0.4, 0.4).alpha(),
            1.0,
            "end fully on the destination"
        );
        // Overshooting the blend duration must clamp, not exceed 1.0.
        assert_eq!(active_blend(10.0, 0.4).alpha(), 1.0, "alpha clamps at 1.0");
    }

    #[test]
    fn active_blend_zero_duration_is_instant() {
        // A zero (or negative) blend duration snaps straight to the destination.
        assert_eq!(active_blend(0.0, 0.0).alpha(), 1.0);
        assert_eq!(active_blend(0.0, -1.0).alpha(), 1.0);
    }

    // ── Trigger queue ──────────────────────────────────────────────────

    #[test]
    fn triggers_drain_in_order_then_empty() {
        let mut m = machine(vec![]);
        m.trigger("run");
        m.trigger("jump");
        assert_eq!(
            m.drain_triggers(),
            vec!["run".to_string(), "jump".to_string()]
        );
        assert!(
            m.drain_triggers().is_empty(),
            "queue must be empty after draining"
        );
    }

    // ── Current-state metadata accessors ───────────────────────────────

    #[test]
    fn metadata_reads_from_state_and_clip_when_present() {
        let clips: Arc<[AnimationClip]> = Arc::from(vec![AnimationClip {
            name: "run".into(),
            duration: 2.5,
            translations: vec![],
            rotations: vec![],
            scales: vec![],
            markers: Vec::new(),
        }]);
        let states = vec![AnimationState::clip("run", 0).once().at_speed(1.5)];
        let m = AnimationStateMachine::new("run", clips, states, vec![]);
        assert_eq!(m.current_clip_index(), Some(0));
        assert!((m.current_clip_duration() - 2.5).abs() < 1e-6);
        assert!((m.current_speed() - 1.5).abs() < 1e-6);
        assert!(!m.is_current_looped());
    }

    fn clip(name: &str, duration: f32) -> AnimationClip {
        AnimationClip {
            name: name.into(),
            duration,
            translations: vec![],
            rotations: vec![],
            scales: vec![],
            markers: Vec::new(),
        }
    }

    /// Along a line: a point's clip alone at the point, linear between two, the outermost beyond
    /// the ends; the weights always sum to one.
    #[test]
    fn a_one_dimensional_space_blends_linearly_and_holds_past_its_ends() {
        let space = BlendSpace::one_d("speed", &[(0, 1.5), (1, 4.6)]);
        let w = |x: f32| space.weights([x, 0.0]);
        assert_eq!(w(1.5), vec![1.0, 0.0]);
        assert_eq!(w(4.6), vec![0.0, 1.0]);
        let half = w(3.05);
        assert!(
            (half[0] - 0.5).abs() < 1e-5 && (half[1] - 0.5).abs() < 1e-5,
            "{half:?}"
        );
        assert_eq!(w(0.0), vec![1.0, 0.0], "below the first point, the first");
        assert_eq!(w(9.0), vec![0.0, 1.0], "past the last, the last");
        // Three along the line: the middle one only between its neighbours.
        let three = BlendSpace::one_d("speed", &[(0, 0.0), (1, 1.0), (2, 2.0)]);
        let at = three.weights([0.5, 0.0]);
        assert!(
            (at[0] - 0.5).abs() < 1e-5 && (at[1] - 0.5).abs() < 1e-5 && at[2].abs() < 1e-6,
            "{at:?}"
        );
    }

    /// In a plane: a point alone at itself, the weights summing to one anywhere, and the centre of
    /// four points around it shared between them evenly.
    #[test]
    fn a_two_dimensional_space_weighs_the_points_around_the_parameter() {
        let space = BlendSpace::two_d(
            "heading",
            &[
                (0, [0.0, 1.0]),
                (1, [1.0, 0.0]),
                (2, [0.0, -1.0]),
                (3, [-1.0, 0.0]),
            ],
        );
        assert_eq!(space.weights([1.0, 0.0]), vec![0.0, 1.0, 0.0, 0.0]);
        for at in [[0.3, 0.4], [-0.9, 0.2], [2.0, 2.0], [0.0, 0.0]] {
            let sum: f32 = space.weights(at).iter().sum();
            assert!((sum - 1.0).abs() < 1e-5, "weights at {at:?} sum to {sum}");
        }
        let centre = space.weights([0.0, 0.0]);
        assert!(centre.iter().all(|w| (w - 0.25).abs() < 1e-5), "{centre:?}");
        // Between forward and right, those two.
        let between = space.weights([0.5, 0.5]);
        assert!(
            between[0] > 0.3 && between[1] > 0.3 && between[2] < 1e-5 && between[3] < 1e-5,
            "{between:?}"
        );
    }

    /// **The clips keep step.** A 1 s walk and a 0.5 s run half and half: both are sampled at the
    /// same phase of their own length, and the phase goes round in the 0.75 s the blended cycle
    /// takes — so after 0.375 s both are half-way through.
    #[test]
    fn a_blended_state_samples_every_clip_at_one_phase() {
        let clips: Arc<[AnimationClip]> = Arc::from(vec![clip("walk", 1.0), clip("run", 0.5)]);
        let state =
            AnimationState::blended("move", BlendSpace::one_d("speed", &[(0, 1.0), (1, 3.0)]));
        let mut m = AnimationStateMachine::new("move", clips, vec![state.clone()], vec![]);
        m.set_parameter("speed", 2.0);
        let rate = m.state_rate(&state, 1.0);
        assert!(
            (rate - 1.0 / 0.75).abs() < 1e-5,
            "the phase goes round in 0.75 s: {rate}"
        );
        let at = m.state_clips(&state, 0.375 * rate);
        assert_eq!(at.len(), 2);
        assert!(
            (at[0].1 - 0.5).abs() < 1e-5,
            "the walk half-way: {:?}",
            at[0]
        );
        assert!(
            (at[1].1 - 0.25).abs() < 1e-5,
            "the run half-way: {:?}",
            at[1]
        );
        assert!((at[0].2 - 0.5).abs() < 1e-5 && (at[1].2 - 0.5).abs() < 1e-5);
        assert_eq!(
            m.current_clip_duration(),
            1.0,
            "a blended state's playhead is a phase"
        );
        // At the run's end of the space the run alone, and the walk weighs nothing.
        m.set_parameter("speed", 3.0);
        assert_eq!(
            m.state_clips(&state, 0.0)
                .iter()
                .map(|c| c.0)
                .collect::<Vec<_>>(),
            vec![1]
        );
        assert_eq!(m.current_clip_index(), Some(1));
    }

    #[test]
    fn a_parameter_never_set_reads_zero() {
        let mut m = machine(vec![]);
        assert_eq!(m.parameter("speed"), [0.0, 0.0]);
        m.set_parameter("speed", 2.0);
        m.set_parameter_2d("heading", [0.5, -1.0]);
        m.set_parameter("speed", 3.0);
        assert_eq!(
            (m.parameter("speed"), m.parameter("heading")),
            ([3.0, 0.0], [0.5, -1.0])
        );
    }

    #[test]
    fn metadata_falls_back_when_state_is_unknown() {
        // `machine` sets current_state = "run" but supplies no states/clips, so every
        // accessor must return its documented default rather than panic/index.
        let m = machine(vec![]);
        assert_eq!(m.current_clip_index(), None);
        assert_eq!(m.current_clip_duration(), 1.0, "missing clip → 1.0");
        assert_eq!(m.current_speed(), 1.0, "missing state → speed 1.0");
        assert!(m.is_current_looped(), "missing state → looped true");
    }

    /// The jump of a game: a ground loop, a jump played once on a trigger, back to the ground when
    /// it ends. Stepped with no skeleton anywhere — the clock is the machine's own.
    fn jumper() -> AnimationStateMachine {
        let clips: Arc<[AnimationClip]> = Arc::from(vec![clip("Idle", 2.0), clip("Jump", 0.8)]);
        AnimationStateMachine::new(
            "ground",
            clips,
            vec![
                AnimationState::clip("ground", 0),
                AnimationState::clip("jump", 1).once(),
            ],
            vec![
                AnimationTransition {
                    from: "*".into(),
                    to: "jump".into(),
                    blend_duration: 0.1,
                    trigger: Some("jump".into()),
                    has_exit_time: false,
                },
                AnimationTransition {
                    from: "jump".into(),
                    to: "ground".into(),
                    blend_duration: 0.2,
                    trigger: None,
                    has_exit_time: true,
                },
            ],
        )
    }

    #[test]
    fn advance_moves_the_playhead_and_wraps_a_looped_state() {
        let mut m = jumper();
        let step = m.advance(0.5).expect("clips and states");
        assert!((m.current_time - 0.5).abs() < 1e-6);
        assert_eq!((step.rate, step.duration, step.wrapped), (1.0, 2.0, false));
        let step = m.advance(1.75).unwrap();
        assert!((m.current_time - 0.25).abs() < 1e-5, "{}", m.current_time);
        assert!(step.wrapped);
    }

    #[test]
    fn advance_takes_a_trigger_fades_in_and_returns_when_the_clip_ends() {
        let mut m = jumper();
        m.advance(0.3);
        m.trigger("jump");
        m.advance(1.0 / 60.0);
        let blend = m.active_blend.as_ref().expect("the trigger started a fade");
        assert_eq!(
            (blend.from_state.as_str(), blend.to_state.as_str()),
            ("ground", "jump")
        );
        // The fade ends: jump is the state, its playhead carried over from the fade.
        for _ in 0..7 {
            m.advance(1.0 / 60.0);
        }
        assert_eq!(m.current_state, "jump");
        assert!(m.active_blend.is_none());
        // The clip plays on to its end and the exit-time rule brings the ground back.
        let mut t = 0.0;
        while m.current_state == "jump" && t < 3.0 {
            m.advance(1.0 / 60.0);
            t += 1.0 / 60.0;
        }
        assert_eq!(
            m.current_state, "ground",
            "the exit-time transition brought it back"
        );
        assert!(
            (0.8..1.2).contains(&t),
            "0.8 s clip, 0.2 s fade: back after {t}"
        );
    }

    #[test]
    fn advance_does_nothing_without_clips_or_states() {
        let mut m = machine(vec![]);
        m.trigger("jump");
        assert!(m.advance(1.0).is_none());
        assert_eq!(m.current_time, 0.0);
        assert_eq!(m.drain_triggers(), ["jump"], "nothing drained either");
    }

    fn marked(name: &str, duration: f32, markers: &[(&str, f32)]) -> AnimationClip {
        markers.iter().fold(
            AnimationClip {
                name: name.to_string(),
                duration,
                translations: vec![],
                rotations: vec![],
                scales: vec![],
                markers: Vec::new(),
            },
            |clip, (m, t)| clip.with_marker(m, *t),
        )
    }

    /// The machine reports each marker its playhead passes, once, on the frame it passes it: a
    /// looped clip's every round, a one-shot's once — including one played while it fades in —
    /// and none the frame after.
    #[test]
    fn a_machine_reports_the_markers_its_playhead_passes() {
        let clips: Arc<[AnimationClip]> = Arc::from(vec![
            marked("idle", 1.0, &[("breath", 0.5)]),
            marked(
                "swing",
                0.7,
                &[("hit_end", 0.43), ("hit_start", 0.27), ("done", 0.7)],
            ),
        ]);
        let transition = |from: &str, to: &str, trigger: Option<&str>| AnimationTransition {
            from: from.to_string(),
            to: to.to_string(),
            blend_duration: 0.1,
            trigger: trigger.map(str::to_string),
            has_exit_time: trigger.is_none(),
        };
        let mut fsm = AnimationStateMachine::new(
            "idle",
            clips,
            vec![
                AnimationState::clip("idle", 0),
                AnimationState::clip("swing", 1).once(),
            ],
            vec![
                transition("idle", "swing", Some("swing")),
                transition("swing", "idle", None),
            ],
        );
        let dt = 1.0 / 60.0;
        let mut heard: Vec<(usize, String)> = Vec::new();
        let mut frame = 0;
        let run = |fsm: &mut AnimationStateMachine,
                   frames: usize,
                   frame: &mut usize,
                   heard: &mut Vec<(usize, String)>| {
            for _ in 0..frames {
                fsm.advance(dt);
                heard.extend(fsm.passed_markers().iter().map(|m| (*frame, m.clone())));
                *frame += 1;
            }
        };
        run(&mut fsm, 180, &mut frame, &mut heard);
        let names = |h: &[(usize, String)]| h.iter().map(|(_, m)| m.clone()).collect::<Vec<_>>();
        assert_eq!(
            names(&heard),
            ["breath", "breath", "breath"],
            "three rounds of idle"
        );
        let breaths: Vec<usize> = heard.iter().map(|(f, _)| *f).collect();
        assert!(
            breaths
                .windows(2)
                .all(|w| (59..=61).contains(&(w[1] - w[0]))),
            "a round apart: {breaths:?}"
        );

        heard.clear();
        fsm.trigger("swing");
        let start = frame;
        run(&mut fsm, 90, &mut frame, &mut heard);
        let swung: Vec<String> = names(&heard)
            .into_iter()
            .filter(|m| m != "breath")
            .collect();
        assert_eq!(swung, ["hit_start", "hit_end", "done"], "{heard:?}");
        let at = |name: &str| heard.iter().find(|(_, m)| m == name).unwrap().0 - start;
        // The swing's playhead starts the frame after the trigger: 0.27 s in is frame 17.
        assert!((16..=18).contains(&at("hit_start")), "{}", at("hit_start"));
        assert!((26..=27).contains(&at("hit_end")), "{}", at("hit_end"));
        assert!((42..=43).contains(&at("done")), "{}", at("done"));
        fsm.advance(dt);
        assert!(fsm.passed_markers().is_empty() || fsm.passed_markers() == ["breath"]);
    }

    /// Backward play meets markers mirrored, and a clip without markers reports none.
    #[test]
    fn markers_are_met_playing_backwards_too() {
        let clips: Arc<[AnimationClip]> =
            Arc::from(vec![marked("rewind", 1.0, &[("a", 0.2), ("b", 0.6)])]);
        let mut fsm = AnimationStateMachine::new(
            "rewind",
            clips,
            vec![AnimationState::clip("rewind", 0).at_speed(-1.0)],
            vec![],
        );
        let mut met = Vec::new();
        for _ in 0..120 {
            fsm.advance(1.0 / 60.0);
            met.extend(fsm.passed_markers().iter().cloned());
        }
        assert_eq!(met, ["b", "a", "b", "a"], "two rounds backwards");
    }
}
