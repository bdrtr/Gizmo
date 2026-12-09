use gizmo_core::system::Schedule;
use gizmo_core::world::World;

/// What a plugin is allowed to reach for: the world and the two schedules.
///
/// # Why this exists
///
/// [`Plugin::build`] used to take `&mut App<State>`, and `App` is whichever runtime the feature
/// flags selected. The two runtimes are **not** mutually exclusive — a windowed build still has
/// [`headless::App`](crate::headless::App) — so binding the trait to one of them meant the other
/// could not accept plugins at all: `headless::App::add_plugin` was `#[cfg]`-ed out of existence
/// in any build with `window` + `render`, and a headless test inside a graphical application had
/// to register systems by hand.
///
/// The fix is this trait rather than a second type parameter: every plugin in the workspace
/// touched exactly three things, so naming those three is enough, and it keeps [`Plugin`]
/// object-safe (`&mut dyn AppLike`) instead of pushing a runtime parameter into thirteen impls
/// and every caller's turbofish.
pub trait AppLike {
    /// Borrow the world and both schedules at once, as separate fields.
    ///
    /// One method rather than three accessors, and that is not a style choice: a plugin that
    /// wants the world *and* a schedule in the same call — `gizmo-ui`'s does — cannot get them
    /// from two `&mut self` methods, because the second borrow overlaps the first. Handing back
    /// one struct of disjoint field borrows is what a plugin had with direct field access, and
    /// what it keeps here.
    fn parts_mut(&mut self) -> AppParts<'_>;
}

/// What an app offers a plugin, in the words an app uses: a plugin's `build` gets a `&mut dyn AppLike`
/// and writes `app.add_systems(Update, (aim, fire).chain())` and `app.insert_resource(Score::default())`,
/// as a game writes them on its `App`. These are methods of the trait object rather than of the trait,
/// because a generic method on the trait would take `dyn AppLike` away; and they are all a plugin needed
/// that it had to spell out through [`parts_mut`](AppLike::parts_mut) and a label's `with_schedule`
/// (`sapan`, the first game written as a plugin, 2026-11-17).
impl dyn AppLike + '_ {
    /// Adds systems to one of the app's schedules: [`Startup`](gizmo_core::system::Startup),
    /// [`Update`](gizmo_core::system::Update) or [`FixedUpdate`](gizmo_core::system::FixedUpdate) — as
    /// `App::add_systems` does. `systems` is one, a tuple of them (no order between them), or
    /// `(a, b).chain()`.
    pub fn add_systems<
        L: gizmo_core::system::ScheduleLabel,
        T,
        C: gizmo_core::system::IntoSystemConfigs<T>,
    >(
        &mut self,
        label: L,
        systems: C,
    ) -> &mut Self {
        let parts = self.parts_mut();
        label.with_schedule(
            parts.world,
            parts.schedule,
            parts.update_schedule,
            |schedule| systems.into_configs(schedule),
        );
        self
    }

    /// Makes `T` an event type — as `App::add_event` does: one queue however many plugins ask, and
    /// every frame of every runtime rotates it once ([`World::update_events`]).
    pub fn add_event<T: Send + Sync + 'static>(&mut self) -> &mut Self {
        self.parts_mut().world.init_events::<T>();
        self
    }

    /// Makes `S` a state machine the app drives, starting in `initial` — as `App::add_state` does
    /// ([`gizmo_core::state::add_state`]): every frame of every runtime applies a queued `State::set`
    /// and runs the hooks below.
    pub fn add_state<S: Clone + PartialEq + Eq + Send + Sync + 'static>(
        &mut self,
        initial: S,
    ) -> &mut Self {
        gizmo_core::state::add_state(self.parts_mut().world, initial);
        self
    }

    /// Runs `hook` with the world every time `state` is entered, the initial state included — as
    /// `App::on_enter` does.
    pub fn on_enter<S, F>(&mut self, state: S, hook: F) -> &mut Self
    where
        S: Clone + PartialEq + Eq + Send + Sync + 'static,
        F: FnMut(&mut World) + Send + Sync + 'static,
    {
        gizmo_core::state::on_enter(self.parts_mut().world, state, hook);
        self
    }

    /// Runs `hook` with the world every time `state` is left — as `App::on_exit` does.
    pub fn on_exit<S, F>(&mut self, state: S, hook: F) -> &mut Self
    where
        S: Clone + PartialEq + Eq + Send + Sync + 'static,
        F: FnMut(&mut World) + Send + Sync + 'static,
    {
        gizmo_core::state::on_exit(self.parts_mut().world, state, hook);
        self
    }

    /// Inserts a resource, replacing any of the same type — as `App::insert_resource` does.
    pub fn insert_resource<R: Send + Sync + 'static>(&mut self, resource: R) -> &mut Self {
        self.parts_mut().world.insert_resource(resource);
        self
    }
}

/// The three pieces of an app a plugin may touch, borrowed disjointly — see [`AppLike::parts_mut`].
pub struct AppParts<'a> {
    /// The ECS world: resources, entities, components.
    pub world: &'a mut World,
    /// The **fixed-timestep** schedule — physics and anything that must not vary with frame rate.
    pub schedule: &'a mut Schedule,
    /// The **per-frame** schedule — input, cameras, UI, anything tied to the rendered frame.
    pub update_schedule: &'a mut Schedule,
}

/// A reusable bundle of application setup logic.
///
/// Plugins encapsulate world/resource/system registration so it can be added to an app in one
/// call via `add_plugin` — on either runtime, since [`build`](Plugin::build) speaks
/// [`AppLike`] rather than a concrete `App`.
///
/// This trait is a deliberate **extension point**: downstream crates and applications are
/// expected to implement it for their own plugin types, so it is intentionally *not* sealed.
/// Future methods, if needed, will be added with default implementations to remain
/// backwards-compatible.
///
/// # A plugin that needs more than [`AppLike`]
///
/// Then it is not a plugin: take the concrete `App` in an ordinary function and call it. The
/// state-typed hooks (`set_setup`, `set_update`, `set_render`) are deliberately outside this
/// trait — a plugin that installed one would decide, for the whole application, what `State` is.
pub trait Plugin {
    /// Applies this plugin's setup to the given app.
    fn build(&self, app: &mut dyn AppLike);
}

macro_rules! impl_plugin_tuple {
    ($($p:ident),+) => {
        /// A tuple of plugins is a plugin, applied left to right: `add_plugins((a, b))`.
        impl<$($p: Plugin),+> Plugin for ($($p,)+) {
            fn build(&self, app: &mut dyn AppLike) {
                #[allow(non_snake_case)]
                let ($($p,)+) = self;
                $($p.build(app);)+
            }
        }
    };
}
impl_plugin_tuple!(A, B);
impl_plugin_tuple!(A, B, C);
impl_plugin_tuple!(A, B, C, D);
impl_plugin_tuple!(A, B, C, D, E);
impl_plugin_tuple!(A, B, C, D, E, F);
impl_plugin_tuple!(A, B, C, D, E, F, G);
impl_plugin_tuple!(A, B, C, D, E, F, G, H);
