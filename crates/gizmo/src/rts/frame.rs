//! Feeding [`RtsController`] from the engine: the input snapshot, the candidates on screen and the
//! ground under the pointer.

use gizmo_core::input::{code_from_name, mouse, Input};
use gizmo_core::window::WindowInfo;
use gizmo_core::{Entity, World};
use gizmo_rts::{
    ArmedCommand, Candidate, ControlGroups, Finger, PlacementGrid, Placing, RtsController,
    RtsFrame, RtsInput, RtsState, Selectable, Selection, TouchGestures,
};

use crate::math::{Vec2, Vec3};
use gizmo_physics_core::components::Transform;

/// Which keys do what (a resource; [`rts_setup`] inserts the defaults).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RtsBindings {
    /// The stop key; `None` leaves stopping to the game's command grid.
    pub stop: Option<u32>,
    /// Disarms a command, stops placing, drops a box in progress. Escape by default.
    pub cancel: u32,
    /// The ground is the plane at this height: what a right click on nothing targets — unless the
    /// world holds a [`HeightField`](crate::terrain::HeightField) resource, which is then the
    /// ground ([`ground_under_cursor`]).
    pub ground_height: f32,
}

impl Default for RtsBindings {
    fn default() -> Self {
        Self {
            stop: None,
            cancel: code_from_name("escape").expect("escape is a named key"),
            ground_height: 0.0,
        }
    }
}

/// The touch screen's side of the rules (a resource; [`rts_setup`] inserts it). Once a finger
/// touches the screen the rules are the touch ones ([`gizmo_rts::touch`], [`RtsController`]'s module)
/// until a mouse button is pressed with no finger down.
#[derive(Clone, Debug, Default)]
pub struct RtsTouch {
    /// Set it for the confirm button a touch screen shows while a building is being placed: the next
    /// [`rts_frame`] puts the building down where its ghost stands (or lays the line drawn) and clears it.
    pub confirm: bool,
    active: bool,
    gestures: Option<TouchGestures>,
    /// The touch in progress came down on the interface: it is the interface's (a drag on the
    /// minimap, a press on a button), not a drag of the view or a tap on the world.
    on_ui: bool,
}

impl RtsTouch {
    /// Whether the player is on the touch screen: the last pointer was a finger.
    #[must_use]
    pub fn active(&self) -> bool {
        self.active
    }
}

/// Seconds the rules have run, for double clicks and double taps (`rts_frame`'s own clock, so a
/// headless test needs no `Time`).
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct RtsClock(pub(super) f64);

/// The last order given and when, on [`RtsClock`]: where the overlay marks it
/// ([`rts_overlays`](super::rts_overlays)).
#[derive(Clone, Copy, Debug)]
pub(super) struct OrderMark {
    pub(super) target: gizmo_rts::OrderTarget,
    pub(super) at: f64,
}

/// Inserts every resource the rules need that the world does not have yet: [`Selection`],
/// [`ControlGroups`], [`ArmedCommand`], [`RtsController`], [`RtsBindings`] and the overlays'
/// [`RtsStyle`](super::RtsStyle). Safe to call again.
pub fn rts_setup(world: &mut World) {
    fn ensure<T: Default + Send + Sync + 'static>(world: &mut World) {
        if world.get_resource::<T>().is_none() {
            world.insert_resource(T::default());
        }
    }
    ensure::<Selection>(world);
    ensure::<ControlGroups>(world);
    ensure::<ArmedCommand>(world);
    ensure::<RtsController>(world);
    ensure::<RtsBindings>(world);
    ensure::<RtsClock>(world);
    ensure::<RtsTouch>(world);
    ensure::<super::RtsStyle>(world);
}

/// The ground under the cursor: on the world's [`HeightField`](crate::terrain::HeightField)
/// resource (centred on the origin) where it has one and the ray meets it, else on the plane at
/// `height`. What a right click on nothing targets and where a building being placed is shown.
pub fn ground_under_cursor(world: &World, height: f32) -> Option<Vec3> {
    let on_field = world
        .get_resource::<crate::terrain::HeightField>()
        .and_then(|field| crate::pointer::cursor_on_heights(world, &field));
    on_field
        .or_else(|| crate::pointer::cursor_on_plane(world, Vec3::new(0.0, height, 0.0), Vec3::Y))
}

/// One frame of selection and orders. Call it before the game's own update, with the frame's
/// `dt`; act on the returned orders and placement. Selected entities that died or lost their
/// [`Selectable`] are dropped from the selection and the control groups first.
///
/// On a touch screen ([`RtsTouch`]) the fingers are read instead of the buttons, and the frame
/// carries what they did ([`RtsFrame::touch`]) for the game's camera.
///
/// A [`Placing`] resource makes the next clicks place that building on the world's
/// [`PlacementGrid`]; the frame removes it when placing ends. Calls [`rts_setup`] if needed.
pub fn rts_frame(world: &mut World, dt: f32) -> RtsFrame {
    rts_setup(world);
    let mut input = snapshot(world, dt);
    let candidates = candidates(world);
    let bindings = *world.get_resource::<RtsBindings>().expect("rts_setup");
    let ground = ground_under_cursor(world, bindings.ground_height);

    let alive = |world: &World, e: Entity| {
        world.live(e).is_some() && world.query::<&Selectable>().get(e).is_some()
    };
    let mut selection = world.remove_resource::<Selection>().unwrap_or_default();
    let mut groups = world.remove_resource::<ControlGroups>().unwrap_or_default();
    let dropped = selection.retain(|e| alive(world, e));
    input.orders_on_tap = {
        let selectable = world.query::<&Selectable>();
        selection
            .entities()
            .iter()
            .any(|&e| selectable.get(e).is_some_and(|s| s.box_select))
    };
    groups.retain(|e| alive(world, e));
    let mut armed = world.remove_resource::<ArmedCommand>().unwrap_or_default();
    let mut placing = world.remove_resource::<Placing>();
    let mut controller = world.remove_resource::<RtsController>().unwrap_or_default();

    let mut frame = {
        let grid = world.get_resource::<PlacementGrid>();
        controller.update(
            &input,
            &candidates,
            ground,
            RtsState {
                selection: &mut selection,
                groups: &mut groups,
                armed: &mut armed,
                placing: &mut placing,
                grid: grid.as_deref(),
            },
        )
    };
    frame.selection_changed |= dropped > 0;
    if let Some(target) = frame.orders.iter().rev().find_map(|o| o.target) {
        world.insert_resource(OrderMark {
            target,
            at: input.now,
        });
    }

    world.insert_resource(selection);
    world.insert_resource(groups);
    world.insert_resource(armed);
    world.insert_resource(controller);
    if let Some(p) = placing {
        world.insert_resource(p);
    }
    frame
}

/// What a click at the pointer would land on now: the [`Selectable`] the rules pick there — the
/// same pick [`rts_frame`] makes for a click or a right click — or `None` over open ground, over
/// the interface, or with no input. For what a game shows before the click: a cursor that says
/// what a right click there would do.
pub fn under_pointer(world: &World) -> Option<Entity> {
    if gizmo_ui::pointer_over_ui(world) {
        return None;
    }
    let (x, y) = world.get_resource::<Input>()?.mouse_position();
    gizmo_rts::selection::pick(&candidates(world), Vec2::new(x, y)).map(|c| c.entity)
}

/// This frame's input as the rules want it.
fn snapshot(world: &mut World, dt: f32) -> RtsInput {
    let now = {
        let mut clock = world.get_resource_mut::<RtsClock>().expect("rts_setup");
        clock.0 += f64::from(dt.max(0.0));
        clock.0
    };
    let over_ui = gizmo_ui::pointer_over_ui(world);
    let view = world
        .get_resource::<WindowInfo>()
        .map_or(Vec2::new(1280.0, 720.0), |w| Vec2::new(w.width, w.height));
    let bindings = *world.get_resource::<RtsBindings>().expect("rts_setup");
    let density = world
        .get_resource::<gizmo_core::window::DisplayScale>()
        .map_or(1.0, |d| d.get());
    let Some(input) = world.get_resource::<Input>() else {
        return RtsInput {
            view,
            now,
            ..Default::default()
        };
    };
    let fingers: Vec<Finger> = input
        .touches()
        .iter()
        .map(|t| Finger {
            id: t.id,
            at: Vec2::new(t.position.0, t.position.1),
            started: t.just_started,
            ended: t.just_ended,
        })
        .collect();
    let mouse_pressed = input.is_mouse_button_just_pressed(mouse::LEFT)
        || input.is_mouse_button_just_pressed(mouse::RIGHT);
    let key = |name: &str| code_from_name(name).is_some_and(|k| input.is_key_pressed(k));
    let (x, y) = input.mouse_position();
    let cancel = input.is_key_just_pressed(bindings.cancel);
    let touch = {
        let mut state = world.get_resource_mut::<RtsTouch>().expect("rts_setup");
        if !fingers.is_empty() {
            state.active = true;
        } else if mouse_pressed {
            state.active = false;
        }
        let active = state.active;
        let gestures = state
            .gestures
            .get_or_insert_with(|| TouchGestures::for_density(density));
        let mut touch = active.then(|| gestures.update(&fingers, now));
        if let Some(t) = touch.as_mut() {
            if fingers.len() == 1 && fingers[0].started {
                state.on_ui = over_ui;
            }
            if state.on_ui {
                *t = gizmo_rts::TouchFrame::default();
            }
        }
        let confirm = std::mem::take(&mut state.confirm);
        touch.map(|t| (t, confirm))
    };
    let input = world.get_resource::<Input>().expect("read above");
    RtsInput {
        touch: touch.map(|(t, _)| t),
        confirm: touch.is_some_and(|(_, c)| c),
        cancel,
        pointer: Vec2::new(x, y),
        view,
        select_pressed: input.is_mouse_button_just_pressed(mouse::LEFT),
        select_released: input.is_mouse_button_just_released(mouse::LEFT),
        order_pressed: input.is_mouse_button_just_pressed(mouse::RIGHT),
        shift: key("lshift") || key("rshift"),
        ctrl: key("lctrl") || key("rctrl"),
        digit: (0..=9u8)
            .find(|d| code_from_name(&d.to_string()).is_some_and(|k| input.is_key_just_pressed(k))),
        stop: bindings.stop.is_some_and(|k| input.is_key_just_pressed(k)),
        over_ui,
        now,
        orders_on_tap: false,
    }
}

/// Every [`Selectable`] entity in front of the camera, projected to the window — except those hidden
/// by `IsHidden`, on themselves or an ancestor: what is not drawn cannot be clicked or boxed (an
/// enemy in the fog of war, a unit inside a building).
fn candidates(world: &World) -> Vec<Candidate> {
    let hidden = crate::systems::render::collect_hidden(
        world,
        &world.query::<&gizmo_core::component::Children>(),
    );
    // The camera's right, for turning a radius in metres into one in pixels.
    let right = crate::renderer::components::active_camera(world)
        .and_then(|id| crate::systems::transform::world_matrix(world, world.live(id)?))
        .map_or(Vec3::X, |m| m.x_axis.truncate().normalize_or_zero());
    let entities: Vec<(Entity, Selectable, Vec3)> = {
        let transforms = world.query::<&Transform>();
        world
            .query::<(Entity, &Selectable)>()
            .iter()
            .filter(|(e, _)| !hidden.contains(e))
            .filter_map(|(e, s)| transforms.get(e).map(|t| (e, *s, t.position)))
            .collect()
    };
    entities
        .into_iter()
        .filter_map(|(entity, s, at)| {
            let centre = at + Vec3::Y * s.height;
            let screen = crate::pointer::world_to_screen(world, centre)?;
            let edge = crate::pointer::world_to_screen(world, centre + right * s.radius)?;
            Some(Candidate {
                entity,
                screen,
                radius_px: screen.distance(edge).max(4.0),
                kind: s.kind,
                box_select: s.box_select,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bundles::CameraBundle;
    use gizmo_core::component::{IsHidden, MeshSource};
    use gizmo_physics_core::components::GlobalTransform;
    use gizmo_rts::{OrderKind, OrderTarget};

    /// A camera 20 m up looking straight down at the origin, an 800 x 600 window, and three
    /// selectable units in a row along X (two of kind 1, one click-only of kind 2).
    fn scene() -> (World, Vec<Entity>) {
        let mut world = World::new();
        world.spawn_bundle(CameraBundle {
            position: Vec3::new(0.0, 20.0, 0.0),
            yaw: -std::f32::consts::FRAC_PI_2,
            pitch: -std::f32::consts::FRAC_PI_2 + 1e-3,
            primary: true,
            ..Default::default()
        });
        world.insert_resource(WindowInfo {
            width: 800.0,
            height: 600.0,
        });
        world.insert_resource(Input::new());
        let units = [
            (-3.0, Selectable::unit(1, 0.5, 0.0)),
            (0.0, Selectable::unit(1, 0.5, 0.0)),
            (3.0, Selectable::click_only(2, 0.5, 0.0)),
        ]
        .map(|(x, s)| {
            world.spawn_bundle((
                Transform::new(Vec3::new(x, 0.0, 0.0)),
                GlobalTransform::default(),
                s,
            ))
        })
        .to_vec();
        (world, units)
    }

    /// One frame with the input as `edit` leaves it; edges are cleared afterwards, as a frame does.
    fn frame(world: &mut World, edit: impl FnOnce(&mut Input)) -> RtsFrame {
        if let Some(mut input) = world.get_resource_mut::<Input>() {
            edit(&mut input);
        }
        let out = rts_frame(world, 1.0 / 60.0);
        if let Some(mut input) = world.get_resource_mut::<Input>() {
            input.begin_frame();
        }
        out
    }

    fn pixel(world: &World, at: Vec3) -> Vec2 {
        crate::pointer::world_to_screen(world, at).expect("in view")
    }

    #[test]
    fn a_box_selects_the_units_under_it_and_a_right_click_orders_them() {
        let (mut world, units) = scene();
        let (a, c) = (
            pixel(&world, Vec3::new(-5.0, 0.0, -2.0)),
            pixel(&world, Vec3::new(5.0, 0.0, 2.0)),
        );
        frame(&mut world, |i| {
            i.set_mouse_position(a.x, a.y);
            i.on_mouse_button_pressed(mouse::LEFT);
        });
        frame(&mut world, |i| i.set_mouse_position(c.x, c.y));
        let boxed = frame(&mut world, |i| i.on_mouse_button_released(mouse::LEFT));
        assert!(boxed.selection_changed);
        assert_eq!(
            world.get_resource::<Selection>().unwrap().entities(),
            &units[..2],
            "the click-only one stays out"
        );

        let ground = pixel(&world, Vec3::new(2.0, 0.0, 6.0));
        let ordered = frame(&mut world, |i| {
            i.set_mouse_position(ground.x, ground.y);
            i.on_mouse_button_pressed(mouse::RIGHT);
        });
        let order = &ordered.orders[0];
        assert_eq!(
            (order.kind, order.units.as_slice()),
            (OrderKind::Smart, &units[..2])
        );
        let Some(OrderTarget::Ground(at)) = order.target else {
            panic!("{:?}", order.target)
        };
        assert!(at.distance(Vec3::new(2.0, 0.0, 6.0)) < 0.05, "{at:?}");
    }

    /// Fingers, through the same `Input` the platform feeds: a tap selects a unit, a tap on the ground
    /// orders it there, a one-finger drag pans and selects nothing; a mouse press goes back to the
    /// mouse's rules.
    #[test]
    fn a_finger_taps_to_select_and_to_order_and_drags_to_pan() {
        use gizmo_core::input::touch::TouchPhase;
        let (mut world, units) = scene();
        let on = pixel(&world, Vec3::new(-3.0, 0.0, 0.0));
        frame(&mut world, |i| {
            i.on_touch(1, TouchPhase::Started, on.x, on.y)
        });
        let tapped = frame(&mut world, |i| i.on_touch(1, TouchPhase::Ended, on.x, on.y));
        assert!(tapped.selection_changed && tapped.touch.is_some());
        assert!(world.get_resource::<RtsTouch>().unwrap().active());
        assert_eq!(
            world.get_resource::<Selection>().unwrap().entities(),
            &units[..1]
        );

        let ground = pixel(&world, Vec3::new(2.0, 0.0, 6.0));
        frame(&mut world, |i| {
            i.on_touch(2, TouchPhase::Started, ground.x, ground.y)
        });
        let ordered = frame(&mut world, |i| {
            i.on_touch(2, TouchPhase::Ended, ground.x, ground.y)
        });
        assert_eq!(
            ordered.orders.len(),
            1,
            "a tap on the ground orders the unit"
        );
        let Some(OrderTarget::Ground(at)) = ordered.orders[0].target else {
            panic!("{:?}", ordered.orders[0].target)
        };
        assert!(at.distance(Vec3::new(2.0, 0.0, 6.0)) < 0.05, "{at:?}");

        frame(&mut world, |i| {
            i.on_touch(3, TouchPhase::Started, 100.0, 100.0)
        });
        let dragged = frame(&mut world, |i| {
            i.on_touch(3, TouchPhase::Moved, 160.0, 100.0)
        });
        assert_eq!(dragged.touch.map(|t| t.pan), Some(Vec2::new(60.0, 0.0)));
        let lifted = frame(&mut world, |i| {
            i.on_touch(3, TouchPhase::Ended, 160.0, 100.0)
        });
        assert!(
            lifted.orders.is_empty() && !lifted.selection_changed,
            "a drag only pans"
        );

        // A finger that came down on the interface drags nothing in the world.
        world.spawn_bundle((gizmo_ui::Node {
            position: Vec2::new(0.0, 0.0),
            size: Vec2::new(200.0, 200.0),
            visible: true,
            ..Default::default()
        },));
        frame(&mut world, |i| {
            i.on_touch(4, TouchPhase::Started, 100.0, 100.0)
        });
        let on_ui = frame(&mut world, |i| {
            i.on_touch(4, TouchPhase::Moved, 400.0, 100.0)
        });
        assert_eq!(
            on_ui.touch.map(|t| t.pan),
            Some(Vec2::ZERO),
            "the interface's drag"
        );
        frame(&mut world, |i| {
            i.on_touch(4, TouchPhase::Ended, 400.0, 100.0)
        });

        frame(&mut world, |i| i.on_mouse_button_pressed(mouse::RIGHT));
        assert!(
            !world.get_resource::<RtsTouch>().unwrap().active(),
            "a mouse again"
        );
    }

    /// On hills, a right click lands on the hill drawn under the cursor, not on the plane beneath it
    /// — which, seen at a slant from a camera, is metres away.
    #[test]
    fn with_a_height_field_a_right_click_lands_on_the_hill() {
        use crate::terrain::{HeightField, TerrainGrid};
        let mut world = World::new();
        world.spawn_bundle(CameraBundle {
            position: Vec3::new(0.0, 30.0, 25.0),
            yaw: -std::f32::consts::FRAC_PI_2,
            pitch: -0.9,
            primary: true,
            ..Default::default()
        });
        world.insert_resource(WindowInfo {
            width: 800.0,
            height: 600.0,
        });
        world.insert_resource(Input::new());
        crate::core::system::System::run(
            &mut crate::systems::transform::TransformPropagateSystem,
            &world,
            0.0,
        );
        let unit = world.spawn_bundle((
            Transform::new(Vec3::new(-12.0, 0.0, 0.0)),
            GlobalTransform::default(),
            Selectable::unit(1, 0.5, 0.0),
        ));
        rts_setup(&mut world);
        world
            .get_resource_mut::<Selection>()
            .unwrap()
            .apply(&[unit], gizmo_rts::SelectMode::Replace);
        // A hill 6 m high at (2, 3).
        let grid = TerrainGrid::spanning(64.0, 64.0, 2.0).unwrap();
        let field = HeightField::from_fn(grid, |p| {
            6.0 * (-(p - Vec2::new(2.0, 3.0)).length_squared() / 50.0).exp()
        })
        .unwrap();
        let top = Vec3::new(2.0, field.height_at(2.0, 3.0), 3.0);
        let click = pixel(&world, top);
        // On the plane, that pixel is ground metres behind the hill.
        world
            .get_resource_mut::<Input>()
            .unwrap()
            .set_mouse_position(click.x, click.y);
        let flat = crate::pointer::cursor_on_plane(&world, Vec3::ZERO, Vec3::Y).unwrap();
        assert!(flat.distance(top) > 3.0, "{flat:?}");
        world.insert_resource(field);
        let ordered = frame(&mut world, |i| {
            i.set_mouse_position(click.x, click.y);
            i.on_mouse_button_pressed(mouse::RIGHT);
        });
        let Some(OrderTarget::Ground(at)) = ordered.orders[0].target else {
            panic!("{:?}", ordered.orders[0].target)
        };
        assert!(at.distance(top) < 0.05, "{at:?} for {top:?}");
    }

    /// An order is marked where it went — a ring on the ground clicked — and the mark is gone after
    /// [`ORDER_MARK_S`](super::super::overlay::ORDER_MARK_S). (Sovereignty's playtest, 2026-11-30:
    /// "they go where I click, but nothing shows where I clicked".)
    #[test]
    fn an_order_is_marked_where_it_went_for_a_moment() {
        let (mut world, units) = scene();
        rts_setup(&mut world);
        world
            .get_resource_mut::<Selection>()
            .unwrap()
            .apply(&units[..1], gizmo_rts::SelectMode::Replace);
        let ground = pixel(&world, Vec3::new(2.0, 0.0, 6.0));
        frame(&mut world, |i| {
            i.set_mouse_position(ground.x, ground.y);
            i.on_mouse_button_pressed(mouse::RIGHT);
        });
        super::super::rts_overlays(&mut world);
        let marks = |world: &World| -> Vec<Vec3> {
            let hidden = world.query::<&IsHidden>();
            world
                .query::<(Entity, &MeshSource, &Transform)>()
                .iter()
                .filter(|(e, m, _)| {
                    m.0 == super::super::overlay::ORDER_MARK_MESH && hidden.get(*e).is_none()
                })
                .map(|(_, _, t)| t.position)
                .collect()
        };
        let shown = marks(&world);
        assert_eq!(shown.len(), 1, "one mark");
        assert!(
            Vec2::new(shown[0].x - 2.0, shown[0].z - 6.0).length() < 0.05,
            "on the ground clicked: {:?}",
            shown[0]
        );
        for _ in 0..40 {
            frame(&mut world, |_| {});
            super::super::rts_overlays(&mut world);
        }
        assert!(marks(&world).is_empty(), "gone after the moment");
    }

    /// A fence is laid by a drag: while the button is held the ghost covers every cell from where
    /// it was pressed to the pointer, and releasing lays them all.
    #[test]
    fn a_line_is_previewed_cell_by_cell_and_laid_on_release() {
        let (mut world, _) = scene();
        rts_setup(&mut world);
        world.insert_resource(PlacementGrid::centred(1.0, 30, 30));
        world.insert_resource(Placing::line(4));
        let from = pixel(&world, Vec3::new(-3.5, 0.0, 2.5));
        let to = pixel(&world, Vec3::new(2.5, 0.0, 2.5));
        frame(&mut world, |i| {
            i.set_mouse_position(from.x, from.y);
            i.on_mouse_button_pressed(mouse::LEFT);
        });
        frame(&mut world, |i| i.set_mouse_position(to.x, to.y));
        super::super::rts_overlays(&mut world);
        let hidden = world.query::<&IsHidden>();
        let ghosts = world
            .query::<(Entity, &MeshSource)>()
            .iter()
            .filter(|(e, m)| m.0 == "standard_cube" && hidden.get(*e).is_none())
            .count();
        assert_eq!(ghosts, 7, "one ghost a cell, -3.5 to 2.5");
        let laid = frame(&mut world, |i| i.on_mouse_button_released(mouse::LEFT))
            .laid
            .expect("a line");
        assert_eq!(laid.cells.len(), 7);
        assert!(world.get_resource::<Placing>().is_none(), "placing ends");
    }

    /// A selected thing gets a ring, not a disc: a torus whose band is about as thick whatever the
    /// ring's size.
    #[test]
    fn the_selection_ring_is_a_ring() {
        let (mut world, units) = scene();
        rts_setup(&mut world);
        world
            .get_resource_mut::<Selection>()
            .unwrap()
            .apply(&units[..1], gizmo_rts::SelectMode::Replace);
        super::super::rts_overlays(&mut world);
        let hidden = world.query::<&IsHidden>();
        let meshes: Vec<String> = world
            .query::<(Entity, &MeshSource)>()
            .iter()
            .filter(|(e, m)| {
                hidden.get(*e).is_none() && (m.0.starts_with("torus") || m.0 == "cylinder")
            })
            .map(|(_, m)| m.0.clone())
            .collect();
        assert_eq!(
            meshes,
            ["torus_1_0.24_40_4"],
            "a 0.5 m ring's band is 0.12 m"
        );
    }

    /// With the interface scaled (a phone's density, a UI size), a bar and the dragged box still sit
    /// on the window points they stand for: a node goes in layout pixels.
    #[test]
    fn the_overlays_sit_where_they_mean_when_the_interface_is_scaled() {
        use crate::rts::{BarMode, HealthBar, RtsStyle};
        use gizmo_ui::{Style, Val};
        let (mut world, units) = scene();
        rts_setup(&mut world);
        world.insert_resource(gizmo_ui::UiScale::fixed(2.0));
        world.get_resource_mut::<RtsStyle>().unwrap().bars = BarMode::Always;
        world.add_component(units[0], HealthBar { fraction: 1.0 });
        super::super::rts_overlays(&mut world);
        let head = pixel(&world, Vec3::new(-3.0, 0.0, 0.0)) / 2.0;
        let size = world.get_resource::<RtsStyle>().unwrap().bar_size;
        let left = Val::Px(head.x - size.x / 2.0);
        assert!(
            world.query::<&Style>().iter().any(|s| s.inset.left == left),
            "a bar at the unit's head, in layout pixels"
        );

        let (a, c) = (Vec2::new(100.0, 100.0), Vec2::new(300.0, 200.0));
        frame(&mut world, |i| {
            i.set_mouse_position(a.x, a.y);
            i.on_mouse_button_pressed(mouse::LEFT);
        });
        world
            .get_resource_mut::<Input>()
            .unwrap()
            .set_mouse_position(c.x, c.y);
        super::super::rts_overlays(&mut world);
        assert!(
            world
                .query::<&Style>()
                .iter()
                .any(|s| s.inset.left == Val::Px(50.0) && s.width == Val::Px(100.0)),
            "the box from 50 to 150"
        );
    }

    /// A unit's health bar is painted under the HUD, though it is spawned after it: a panel the
    /// unit walks behind keeps its buttons clear (Sovereignty, 2026-12-09: the selection panel
    /// striped with its army's bars).
    #[test]
    fn a_health_bar_is_painted_under_the_hud() {
        use crate::rts::{BarMode, HealthBar, RtsStyle};
        let (mut world, units) = scene();
        rts_setup(&mut world);
        let panel = world.spawn_bundle(gizmo_ui::NodeBundle::default());
        world.get_resource_mut::<RtsStyle>().unwrap().bars = BarMode::Always;
        world.add_component(units[0], HealthBar { fraction: 0.5 });
        super::super::rts_overlays(&mut world);
        let bar = world
            .query::<(Entity, &gizmo_ui::Style)>()
            .iter()
            .find(|(_, s)| {
                s.position_type == gizmo_ui::PositionType::Absolute
                    && s.height == gizmo_ui::Val::Px(5.0)
            })
            .map(|(e, _)| e)
            .expect("a bar");
        let fill = world
            .query::<&gizmo_core::component::Children>()
            .get(bar)
            .and_then(|c| c.0.first().copied())
            .expect("its fill");
        let hud = gizmo_ui::ui_layer(&world, panel);
        assert!(
            gizmo_ui::ui_layer(&world, bar) < hud,
            "the bar under the panel"
        );
        assert!(gizmo_ui::ui_layer(&world, fill) < hud, "its fill too");
    }

    /// What is under the pointer is what a click there would pick: the unit, then nothing over the
    /// ground beside it.
    #[test]
    fn under_the_pointer_is_what_a_click_would_pick() {
        let (world, units) = scene();
        let on = pixel(&world, Vec3::new(3.0, 0.0, 0.0));
        world
            .get_resource_mut::<Input>()
            .unwrap()
            .set_mouse_position(on.x, on.y);
        assert_eq!(
            under_pointer(&world),
            Some(units[2]),
            "the click-only unit is under it too"
        );
        let off = pixel(&world, Vec3::new(1.5, 0.0, 4.0));
        world
            .get_resource_mut::<Input>()
            .unwrap()
            .set_mouse_position(off.x, off.y);
        assert_eq!(under_pointer(&world), None);
    }

    /// What the fog of war hides cannot be picked or marked: a hidden unit is not under the pointer,
    /// a box over it leaves it out, and selected it gets no ring and no bar — until it is shown.
    #[test]
    fn a_hidden_unit_is_not_picked_and_shows_no_overlay() {
        use crate::rts::{BarMode, HealthBar, RtsStyle};
        let (mut world, units) = scene();
        rts_setup(&mut world);
        world.get_resource_mut::<RtsStyle>().unwrap().bars = BarMode::Always;
        world.add_component(units[1], HealthBar { fraction: 0.5 });
        world.add_component(units[1], IsHidden);
        let on = pixel(&world, Vec3::new(0.0, 0.0, 0.0));
        world
            .get_resource_mut::<Input>()
            .unwrap()
            .set_mouse_position(on.x, on.y);
        assert_eq!(
            under_pointer(&world),
            None,
            "a click there lands on the ground"
        );

        let (a, c) = (
            pixel(&world, Vec3::new(-5.0, 0.0, -2.0)),
            pixel(&world, Vec3::new(5.0, 0.0, 2.0)),
        );
        frame(&mut world, |i| {
            i.set_mouse_position(a.x, a.y);
            i.on_mouse_button_pressed(mouse::LEFT);
        });
        frame(&mut world, |i| i.set_mouse_position(c.x, c.y));
        frame(&mut world, |i| i.on_mouse_button_released(mouse::LEFT));
        assert_eq!(
            world.get_resource::<Selection>().unwrap().entities(),
            &units[..1],
            "the box leaves it out"
        );

        // Selected by the game (it was in sight when picked), then hidden: no ring, no bar.
        world
            .get_resource_mut::<Selection>()
            .unwrap()
            .apply(&units[..2], gizmo_rts::SelectMode::Replace);
        let overlays = |world: &mut World| {
            super::super::rts_overlays(world);
            let hidden = world.query::<&IsHidden>();
            let rings = world
                .query::<(Entity, &MeshSource)>()
                .iter()
                .filter(|(e, m)| hidden.get(*e).is_none() && m.0.starts_with("torus_1_0.24"))
                .count();
            let bars = world
                .query::<&gizmo_ui::Style>()
                .iter()
                .filter(|s| {
                    s.position_type == gizmo_ui::PositionType::Absolute
                        && s.height == gizmo_ui::Val::Px(5.0)
                })
                .count();
            (rings, bars)
        };
        assert_eq!(
            overlays(&mut world),
            (1, 0),
            "a ring under the shown unit only, and no bar over the hidden one"
        );
        world.remove_component::<IsHidden>(units[1]);
        assert_eq!(
            overlays(&mut world),
            (2, 1),
            "shown again: its ring and its bar"
        );
        world.add_component(units[1], IsHidden);
        assert_eq!(overlays(&mut world), (1, 0), "hidden again: both gone");
    }

    #[test]
    fn a_despawned_unit_leaves_the_selection_and_its_groups() {
        let (mut world, units) = scene();
        rts_setup(&mut world);
        world
            .get_resource_mut::<Selection>()
            .unwrap()
            .apply(&units[..2], gizmo_rts::SelectMode::Replace);
        world
            .get_resource_mut::<ControlGroups>()
            .unwrap()
            .assign(1, &units[..2]);
        let gone = world.live(units[0]).unwrap();
        world.despawn(gone);
        let out = frame(&mut world, |_| {});
        assert!(out.selection_changed);
        assert_eq!(
            world.get_resource::<Selection>().unwrap().entities(),
            &units[1..2]
        );
        assert_eq!(
            world.get_resource::<ControlGroups>().unwrap().get(1),
            &units[1..2]
        );
    }
}
