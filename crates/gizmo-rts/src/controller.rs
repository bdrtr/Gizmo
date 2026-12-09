//! The rules of a strategy game's pointer and keys, as one function of one frame.
//!
//! [`RtsController::update`] takes what the player did this frame ([`RtsInput`]), what is on
//! screen ([`Candidate`]s and the ground under the pointer) and the state it may change
//! ([`RtsState`]), and returns the orders and placements that came of it ([`RtsFrame`]). It reads
//! no device and draws nothing, so every rule is tested here without a window; the facade's
//! `gizmo::rts` feeds it from `Input` and the camera.
//!
//! Precedence, first match wins: Escape cancels; a building being placed takes the clicks; an
//! armed command takes the next click; otherwise the left button selects and the right one orders.
//!
//! On a touch screen ([`RtsInput::touch`]) a finger has one button, so the rules are its own
//! (`update_touch`): a tap on one of the player's units selects it (twice, every one of its kind on
//! screen); a tap on anything else — the ground, a tree, an enemy, a building — orders the selection
//! there when it holds units ([`RtsInput::orders_on_tap`]), and selects it when it does not; a finger
//! held and lifted selects what is under it or nothing; held and dragged, it boxes. A building being
//! placed follows the finger and is put down by the confirm button ([`RtsInput::confirm`]); a line,
//! drawn by a drag from end to end, is laid by it too.

use gizmo_math::{Vec2, Vec3};

use crate::gesture::{Gesture, PointerGesture};
use crate::groups::ControlGroups;
use crate::order::{ArmedCommand, OrderKind, OrderRequest, OrderTarget};
use crate::placement::{LineConfirmed, PlacementConfirmed, PlacementGrid, Placing};
use crate::selection::{in_box, pick, same_kind, Candidate, SelectMode, Selection};
use crate::touch::{TouchFrame, TouchGesture};

/// What the player did this frame. Edges (`*_pressed`, `*_released`) are true for one frame only.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RtsInput {
    /// The pointer, window pixels from the top-left.
    pub pointer: Vec2,
    /// The window's size, pixels.
    pub view: Vec2,
    /// The select button (left) went down.
    pub select_pressed: bool,
    /// The select button came up.
    pub select_released: bool,
    /// The order button (right) went down.
    pub order_pressed: bool,
    /// Shift is held: add to the selection, queue the order, place another.
    pub shift: bool,
    /// Ctrl is held: a digit stores a control group.
    pub ctrl: bool,
    /// A digit key went down: `0..=9`.
    pub digit: Option<u8>,
    /// The stop key went down.
    pub stop: bool,
    /// Escape went down: disarm, stop placing, drop a box in progress.
    pub cancel: bool,
    /// The pointer is over the game's UI: presses there are the UI's, not the world's.
    pub over_ui: bool,
    /// Seconds since the game started (for double clicks and double taps).
    pub now: f64,
    /// On a touch screen, what the fingers did ([`crate::touch`]): the touch rules then, and the
    /// buttons above are not read.
    pub touch: Option<TouchFrame>,
    /// The selection holds one of the player's units — something a box takes: a touch screen's tap
    /// on anything that is not one orders it rather than selecting.
    pub orders_on_tap: bool,
    /// A touch screen's confirm button: put the building being placed down where its ghost stands,
    /// or lay the line drawn.
    pub confirm: bool,
}

/// The state a frame may change. All of it is the game's resources.
#[derive(Debug)]
pub struct RtsState<'a> {
    /// What is selected; clicks, boxes and group recalls change it.
    pub selection: &'a mut Selection,
    /// The control groups; digit keys store and recall them.
    pub groups: &'a mut ControlGroups,
    /// A command waiting for its target; the next click fires it.
    pub armed: &'a mut ArmedCommand,
    /// `Some` while a building is being placed.
    pub placing: &'a mut Option<Placing>,
    /// The placement grid, when the game has one.
    pub grid: Option<&'a PlacementGrid>,
}

/// What came of a frame.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RtsFrame {
    /// Orders given, in the order they were given.
    pub orders: Vec<OrderRequest>,
    /// A building put down.
    pub placed: Option<PlacementConfirmed>,
    /// A line of pieces laid (a fence, a wall, a road).
    pub laid: Option<LineConfirmed>,
    /// A control group recalled: its slot, and whether it was tapped twice (look at it).
    pub recalled: Option<(usize, bool)>,
    /// The selection changed.
    pub selection_changed: bool,
    /// On a touch screen, what the fingers did: the game moves its camera by the drag
    /// ([`TouchFrame::pan`]) and the pinch, which the rules leave alone.
    pub touch: Option<TouchFrame>,
}

/// The pointer and key rules (keep one, as a resource, across frames).
#[derive(Clone, Debug, Default)]
pub struct RtsController {
    gesture: PointerGesture,
    last_recall: Option<(u8, f64)>,
    /// A touch box being dragged, for [`dragging`](Self::dragging).
    touch_box: Option<(Vec2, Vec2)>,
}

/// Seconds within which a second tap of the same digit means "look at the group".
pub const DOUBLE_TAP_S: f64 = 0.3;

impl RtsController {
    /// The box being dragged right now, if any: `(min, max)` in pixels, for drawing it.
    pub fn dragging(&self, pointer: Vec2) -> Option<(Vec2, Vec2)> {
        self.touch_box.or_else(|| self.gesture.dragging(pointer))
    }

    /// Runs one frame of rules. `ground` is the point on the ground under the pointer, if any.
    pub fn update(
        &mut self,
        input: &RtsInput,
        candidates: &[Candidate],
        ground: Option<Vec3>,
        state: RtsState<'_>,
    ) -> RtsFrame {
        if let Some(touch) = input.touch {
            return self.update_touch(input, &touch, candidates, ground, state);
        }
        self.touch_box = None;
        let mut frame = RtsFrame::default();
        let RtsState {
            selection,
            groups,
            armed,
            placing,
            grid,
        } = state;
        let world_press = input.select_pressed && !input.over_ui;
        let under = || pick(candidates, input.pointer);

        if input.cancel {
            *armed = ArmedCommand(None);
            *placing = None;
            self.gesture.cancel();
            return frame;
        }

        if let Some(p) = placing.as_mut().filter(|p| p.line) {
            if input.order_pressed {
                *placing = None;
            } else if let (Some(grid), Some(at)) = (grid, ground) {
                if world_press {
                    p.anchor = Some(grid.cell_at(at));
                } else if input.select_released && p.anchor.is_some() {
                    let cells: Vec<_> = p
                        .cells(grid, at)
                        .into_iter()
                        .filter(|c| grid.fits(*c, p.footing))
                        .collect();
                    p.anchor = None;
                    if !cells.is_empty() {
                        frame.laid = Some(LineConfirmed {
                            kind: p.kind,
                            cells,
                            queued: input.shift,
                        });
                    }
                    if !input.shift {
                        *placing = None;
                    }
                }
            }
            return frame;
        }

        if let Some(p) = *placing {
            if input.order_pressed {
                *placing = None;
            } else if world_press {
                if let (Some(grid), Some(at)) = (grid, ground) {
                    let cells = grid.footprint_at(at, p.size);
                    if grid.fits(cells, p.footing) {
                        frame.placed = Some(PlacementConfirmed {
                            kind: p.kind,
                            cells,
                            queued: input.shift,
                        });
                        if !input.shift {
                            *placing = None;
                        }
                    }
                }
            }
            return frame;
        }

        if let Some(command) = armed.0 {
            if input.order_pressed {
                *armed = ArmedCommand(None);
            } else if world_press {
                let target = under()
                    .map(|c| OrderTarget::Entity(c.entity))
                    .or(ground.map(OrderTarget::Ground));
                if let (Some(target), false) = (target, selection.is_empty()) {
                    frame.orders.push(OrderRequest {
                        units: selection.entities().to_vec(),
                        kind: OrderKind::Command(command),
                        target: Some(target),
                        queued: input.shift,
                    });
                    if !input.shift {
                        *armed = ArmedCommand(None);
                    }
                }
            }
            return frame;
        }

        if world_press {
            self.gesture.press(input.pointer);
        }
        if input.select_released {
            if let Some(gesture) = self.gesture.release(input.pointer, input.now) {
                frame.selection_changed |= match gesture {
                    Gesture::Click { at, double } => match pick(candidates, at) {
                        Some(hit) if double => {
                            let all = same_kind(candidates, hit.kind, (Vec2::ZERO, input.view));
                            selection.apply(
                                &all,
                                if input.shift {
                                    SelectMode::Add
                                } else {
                                    SelectMode::Replace
                                },
                            )
                        }
                        Some(hit) => selection.apply(
                            &[hit.entity],
                            if input.shift {
                                SelectMode::Toggle
                            } else {
                                SelectMode::Replace
                            },
                        ),
                        None if !input.shift => selection.apply(&[], SelectMode::Replace),
                        None => false,
                    },
                    Gesture::Box { min, max } => selection.apply(
                        &in_box(candidates, min, max),
                        if input.shift {
                            SelectMode::Add
                        } else {
                            SelectMode::Replace
                        },
                    ),
                };
            }
        }

        if input.order_pressed && !input.over_ui && !selection.is_empty() {
            let target = under()
                .map(|c| OrderTarget::Entity(c.entity))
                .or(ground.map(OrderTarget::Ground));
            if let Some(target) = target {
                frame.orders.push(OrderRequest {
                    units: selection.entities().to_vec(),
                    kind: OrderKind::Smart,
                    target: Some(target),
                    queued: input.shift,
                });
            }
        }
        if input.stop && !selection.is_empty() {
            frame.orders.push(OrderRequest {
                units: selection.entities().to_vec(),
                kind: OrderKind::Stop,
                target: None,
                queued: false,
            });
        }

        if let Some(digit) = input.digit {
            let slot = usize::from(digit);
            if input.ctrl {
                groups.assign(slot, selection.entities());
            } else if input.shift {
                groups.add(slot, selection.entities());
            } else {
                frame.selection_changed |= selection.apply(groups.get(slot), SelectMode::Replace);
                let double = self
                    .last_recall
                    .is_some_and(|(d, t)| d == digit && input.now - t <= DOUBLE_TAP_S);
                self.last_recall = if double {
                    None
                } else {
                    Some((digit, input.now))
                };
                frame.recalled = Some((slot, double));
            }
        }
        frame
    }

    /// The touch rules (see the module): one frame of fingers. `ground` is under the finger (or
    /// under where the last one lifted).
    fn update_touch(
        &mut self,
        input: &RtsInput,
        touch: &TouchFrame,
        candidates: &[Candidate],
        ground: Option<Vec3>,
        state: RtsState<'_>,
    ) -> RtsFrame {
        let mut frame = RtsFrame {
            touch: Some(*touch),
            ..RtsFrame::default()
        };
        let RtsState {
            selection,
            armed,
            placing,
            grid,
            ..
        } = state;
        self.touch_box = touch.boxing;
        if input.cancel {
            *armed = ArmedCommand(None);
            *placing = None;
            self.touch_box = None;
            return frame;
        }
        // The finger on the ground — not one that came down on the interface.
        let trace = touch.trace.filter(|_| !input.over_ui);

        if let Some(p) = placing.as_mut() {
            // One finger moves the ghost or draws the line, not the view; two still do.
            frame.touch = Some(TouchFrame {
                pan: Vec2::ZERO,
                ..*touch
            });
            let Some(grid) = grid else { return frame };
            if let (Some(trace), Some(at)) = (trace, ground) {
                let cell = grid.cell_at(at);
                // A line is drawn by a drag from one end to the other; a building follows the finger.
                if p.line && trace.started {
                    p.anchor = Some(cell);
                }
                p.held = Some(cell);
            }
            if input.confirm {
                if let Some(at) = p.held_at(grid) {
                    if p.line {
                        let cells: Vec<_> = p
                            .cells(grid, at)
                            .into_iter()
                            .filter(|c| grid.fits(*c, p.footing))
                            .collect();
                        if p.anchor.is_some() && !cells.is_empty() {
                            frame.laid = Some(LineConfirmed {
                                kind: p.kind,
                                cells,
                                queued: false,
                            });
                            *placing = None;
                        }
                    } else {
                        let cells = grid.footprint_at(at, p.size);
                        if grid.fits(cells, p.footing) {
                            frame.placed = Some(PlacementConfirmed {
                                kind: p.kind,
                                cells,
                                queued: false,
                            });
                            *placing = None;
                        }
                    }
                }
            }
            return frame;
        }

        let Some(gesture) = touch.gesture.filter(|_| !input.over_ui) else {
            return frame;
        };
        let target = |at: Vec2| {
            pick(candidates, at)
                .map(|c| OrderTarget::Entity(c.entity))
                .or(ground.map(OrderTarget::Ground))
        };
        if let Some(command) = armed.0 {
            if let TouchGesture::Tap { at, .. } = gesture {
                if let (Some(target), false) = (target(at), selection.is_empty()) {
                    frame.orders.push(OrderRequest {
                        units: selection.entities().to_vec(),
                        kind: OrderKind::Command(command),
                        target: Some(target),
                        queued: false,
                    });
                    *armed = ArmedCommand(None);
                }
            }
            return frame;
        }
        frame.selection_changed |= match gesture {
            TouchGesture::Tap { at, double } => match pick(candidates, at) {
                Some(hit) if hit.box_select && double => selection.apply(
                    &same_kind(candidates, hit.kind, (Vec2::ZERO, input.view)),
                    SelectMode::Replace,
                ),
                Some(hit) if hit.box_select => selection.apply(&[hit.entity], SelectMode::Replace),
                _ if input.orders_on_tap => {
                    if let Some(target) = target(at) {
                        frame.orders.push(OrderRequest {
                            units: selection.entities().to_vec(),
                            kind: OrderKind::Smart,
                            target: Some(target),
                            queued: false,
                        });
                    }
                    false
                }
                Some(hit) => selection.apply(&[hit.entity], SelectMode::Replace),
                None => selection.apply(&[], SelectMode::Replace),
            },
            TouchGesture::Hold { at } => selection.apply(
                &pick(candidates, at)
                    .map(|c| c.entity)
                    .into_iter()
                    .collect::<Vec<_>>(),
                SelectMode::Replace,
            ),
            TouchGesture::Box { min, max } => {
                selection.apply(&in_box(candidates, min, max), SelectMode::Replace)
            }
        };
        frame
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::placement::{CellRect, Footing};
    use gizmo_core::{Entity, World};

    struct Fixture {
        controller: RtsController,
        selection: Selection,
        groups: ControlGroups,
        armed: ArmedCommand,
        placing: Option<Placing>,
        grid: PlacementGrid,
        units: Vec<Entity>,
        candidates: Vec<Candidate>,
    }

    impl Fixture {
        /// Three units of kind 1 in a row at x = 100, 140, 180 (y = 100) and a building of kind 9.
        fn new() -> Self {
            let mut world = World::new();
            let units: Vec<Entity> = (0..4).map(|_| world.spawn()).collect();
            let candidates = vec![
                Candidate {
                    entity: units[0],
                    screen: Vec2::new(100.0, 100.0),
                    radius_px: 12.0,
                    kind: 1,
                    box_select: true,
                },
                Candidate {
                    entity: units[1],
                    screen: Vec2::new(140.0, 100.0),
                    radius_px: 12.0,
                    kind: 1,
                    box_select: true,
                },
                Candidate {
                    entity: units[2],
                    screen: Vec2::new(180.0, 100.0),
                    radius_px: 12.0,
                    kind: 1,
                    box_select: true,
                },
                Candidate {
                    entity: units[3],
                    screen: Vec2::new(400.0, 300.0),
                    radius_px: 40.0,
                    kind: 9,
                    box_select: false,
                },
            ];
            Self {
                controller: RtsController::default(),
                selection: Selection::default(),
                groups: ControlGroups::default(),
                armed: ArmedCommand::default(),
                placing: None,
                grid: PlacementGrid::centred(2.0, 20, 20),
                units,
                candidates,
            }
        }

        fn run(&mut self, input: RtsInput, ground: Option<Vec3>) -> RtsFrame {
            let input = RtsInput {
                view: Vec2::new(1280.0, 720.0),
                ..input
            };
            self.controller.update(
                &input,
                &self.candidates,
                ground,
                RtsState {
                    selection: &mut self.selection,
                    groups: &mut self.groups,
                    armed: &mut self.armed,
                    placing: &mut self.placing,
                    grid: Some(&self.grid),
                },
            )
        }

        fn click(&mut self, at: Vec2, shift: bool, now: f64) -> RtsFrame {
            self.run(
                RtsInput {
                    pointer: at,
                    select_pressed: true,
                    shift,
                    now,
                    ..Default::default()
                },
                None,
            );
            self.run(
                RtsInput {
                    pointer: at,
                    select_released: true,
                    shift,
                    now,
                    ..Default::default()
                },
                None,
            )
        }

        fn drag(&mut self, from: Vec2, to: Vec2, shift: bool) -> RtsFrame {
            self.run(
                RtsInput {
                    pointer: from,
                    select_pressed: true,
                    shift,
                    ..Default::default()
                },
                None,
            );
            self.run(
                RtsInput {
                    pointer: to,
                    select_released: true,
                    shift,
                    ..Default::default()
                },
                None,
            )
        }
    }

    #[test]
    fn click_box_shift_and_double_click() {
        let mut f = Fixture::new();
        f.click(Vec2::new(101.0, 99.0), false, 0.0);
        assert_eq!(f.selection.entities(), &[f.units[0]]);
        f.click(Vec2::new(141.0, 100.0), true, 1.0);
        assert_eq!(
            f.selection.entities(),
            &[f.units[0], f.units[1]],
            "shift-click adds"
        );
        f.click(Vec2::new(141.0, 100.0), true, 2.0);
        assert_eq!(
            f.selection.entities(),
            &[f.units[0]],
            "shift-click again removes"
        );

        let frame = f.drag(Vec2::new(80.0, 80.0), Vec2::new(500.0, 400.0), false);
        assert!(frame.selection_changed);
        assert_eq!(
            f.selection.entities(),
            &f.units[..3],
            "the box skips the building"
        );

        f.click(Vec2::new(400.0, 300.0), false, 3.0);
        assert_eq!(
            f.selection.entities(),
            &[f.units[3]],
            "a click takes a building"
        );
        f.click(Vec2::new(600.0, 600.0), false, 4.0);
        assert!(f.selection.is_empty(), "a click on nothing clears");

        f.click(Vec2::new(180.0, 100.0), false, 5.0);
        f.click(Vec2::new(180.0, 100.0), false, 5.2);
        assert_eq!(
            f.selection.entities(),
            &f.units[..3],
            "double click: every kind 1 on screen"
        );
    }

    #[test]
    fn right_click_orders_the_selection_at_what_is_under_the_pointer() {
        let mut f = Fixture::new();
        let none = f.run(
            RtsInput {
                order_pressed: true,
                ..Default::default()
            },
            Some(Vec3::X),
        );
        assert!(none.orders.is_empty(), "nothing selected, nothing ordered");

        f.click(Vec2::new(100.0, 100.0), false, 0.0);
        let ground = f.run(
            RtsInput {
                pointer: Vec2::new(700.0, 500.0),
                order_pressed: true,
                shift: true,
                ..Default::default()
            },
            Some(Vec3::new(5.0, 0.0, 3.0)),
        );
        assert_eq!(
            ground.orders,
            vec![OrderRequest {
                units: vec![f.units[0]],
                kind: OrderKind::Smart,
                target: Some(OrderTarget::Ground(Vec3::new(5.0, 0.0, 3.0))),
                queued: true
            }]
        );
        let thing = f.run(
            RtsInput {
                pointer: Vec2::new(400.0, 300.0),
                order_pressed: true,
                ..Default::default()
            },
            Some(Vec3::ZERO),
        );
        assert_eq!(
            thing.orders[0].target,
            Some(OrderTarget::Entity(f.units[3])),
            "a thing beats the ground under it"
        );

        let stop = f.run(
            RtsInput {
                stop: true,
                ..Default::default()
            },
            None,
        );
        assert_eq!(stop.orders[0].kind, OrderKind::Stop);
    }

    #[test]
    fn an_armed_command_takes_the_next_click_and_right_click_disarms() {
        let mut f = Fixture::new();
        f.click(Vec2::new(100.0, 100.0), false, 0.0);
        f.armed = ArmedCommand(Some(42));
        let fired = f.run(
            RtsInput {
                pointer: Vec2::new(700.0, 500.0),
                select_pressed: true,
                ..Default::default()
            },
            Some(Vec3::Z),
        );
        assert_eq!(fired.orders[0].kind, OrderKind::Command(42));
        assert_eq!(f.armed, ArmedCommand(None), "fired once without shift");
        assert_eq!(
            f.selection.entities(),
            &[f.units[0]],
            "the aiming click did not change the selection"
        );

        f.armed = ArmedCommand(Some(42));
        f.run(
            RtsInput {
                order_pressed: true,
                ..Default::default()
            },
            Some(Vec3::Z),
        );
        assert_eq!(f.armed, ArmedCommand(None));
    }

    /// A line is laid by a drag: pressed on one cell, released on another, every free cell
    /// between them laid, a taken one left out; then placing ends.
    fn touched(
        gesture: Option<TouchGesture>,
        trace: Option<crate::touch::Trace>,
    ) -> Option<TouchFrame> {
        Some(TouchFrame {
            gesture,
            trace,
            ..TouchFrame::default()
        })
    }

    fn tap(at: Vec2, double: bool) -> Option<TouchFrame> {
        touched(Some(TouchGesture::Tap { at, double }), None)
    }

    #[test]
    fn a_tap_selects_a_unit_and_orders_the_selection_elsewhere() {
        let mut f = Fixture::new();
        let ground = Some(Vec3::new(3.0, 0.0, 3.0));
        assert!(
            f.run(
                RtsInput {
                    touch: tap(Vec2::new(100.0, 100.0), false),
                    ..Default::default()
                },
                ground
            )
            .selection_changed
        );
        assert_eq!(f.selection.entities(), &[f.units[0]]);

        // With a unit selected, a tap on the ground or the building orders it there.
        let on_ground = f.run(
            RtsInput {
                touch: tap(Vec2::new(600.0, 600.0), false),
                orders_on_tap: true,
                ..Default::default()
            },
            ground,
        );
        assert_eq!(on_ground.orders.len(), 1);
        assert_eq!(
            (on_ground.orders[0].kind, on_ground.orders[0].target),
            (
                OrderKind::Smart,
                Some(OrderTarget::Ground(Vec3::new(3.0, 0.0, 3.0)))
            )
        );
        let on_building = f.run(
            RtsInput {
                touch: tap(Vec2::new(400.0, 300.0), false),
                orders_on_tap: true,
                ..Default::default()
            },
            ground,
        );
        assert_eq!(
            on_building.orders[0].target,
            Some(OrderTarget::Entity(f.units[3]))
        );
        assert_eq!(
            f.selection.entities(),
            &[f.units[0]],
            "ordering keeps the selection"
        );

        // A tap on another unit of the player's selects it; a double tap its whole kind.
        f.run(
            RtsInput {
                touch: tap(Vec2::new(140.0, 100.0), true),
                orders_on_tap: true,
                ..Default::default()
            },
            ground,
        );
        assert_eq!(f.selection.len(), 3);

        // Without units selected a tap selects the building, and one on the ground clears.
        f.selection.apply(&[], SelectMode::Replace);
        f.run(
            RtsInput {
                touch: tap(Vec2::new(400.0, 300.0), false),
                ..Default::default()
            },
            ground,
        );
        assert_eq!(f.selection.entities(), &[f.units[3]]);
        f.run(
            RtsInput {
                touch: tap(Vec2::new(600.0, 600.0), false),
                ..Default::default()
            },
            ground,
        );
        assert!(f.selection.is_empty());
    }

    #[test]
    fn a_held_finger_selects_or_clears_and_a_dragged_one_boxes() {
        let mut f = Fixture::new();
        f.run(
            RtsInput {
                touch: touched(
                    Some(TouchGesture::Box {
                        min: Vec2::new(80.0, 80.0),
                        max: Vec2::new(160.0, 120.0),
                    }),
                    None,
                ),
                orders_on_tap: true,
                ..Default::default()
            },
            None,
        );
        assert_eq!(f.selection.len(), 2);
        let held = f.run(
            RtsInput {
                touch: touched(
                    Some(TouchGesture::Hold {
                        at: Vec2::new(600.0, 600.0),
                    }),
                    None,
                ),
                orders_on_tap: true,
                ..Default::default()
            },
            None,
        );
        assert!(
            held.orders.is_empty() && f.selection.is_empty(),
            "a hold on nothing clears, never orders"
        );
        // A box in progress is what the overlay draws.
        let boxing = (Vec2::new(1.0, 2.0), Vec2::new(30.0, 40.0));
        f.run(
            RtsInput {
                touch: Some(TouchFrame {
                    boxing: Some(boxing),
                    ..TouchFrame::default()
                }),
                ..Default::default()
            },
            None,
        );
        assert_eq!(f.controller.dragging(Vec2::ZERO), Some(boxing));
    }

    #[test]
    fn a_touch_on_the_interface_is_not_the_worlds_and_an_armed_command_takes_a_tap() {
        let mut f = Fixture::new();
        f.selection.apply(&[f.units[0]], SelectMode::Replace);
        let over = f.run(
            RtsInput {
                touch: tap(Vec2::new(600.0, 600.0), false),
                orders_on_tap: true,
                over_ui: true,
                ..Default::default()
            },
            Some(Vec3::ZERO),
        );
        assert!(over.orders.is_empty());
        f.armed = ArmedCommand(Some(4));
        let armed = f.run(
            RtsInput {
                touch: tap(Vec2::new(600.0, 600.0), false),
                orders_on_tap: true,
                ..Default::default()
            },
            Some(Vec3::ZERO),
        );
        assert_eq!(armed.orders[0].kind, OrderKind::Command(4));
        assert_eq!(f.armed, ArmedCommand(None));
    }

    #[test]
    fn a_building_follows_the_finger_and_the_confirm_button_puts_it_down() {
        let mut f = Fixture::new();
        f.placing = Some(Placing::new(5, (2, 2)));
        let trace = |at: Vec2, started: bool| {
            touched(
                None,
                Some(crate::touch::Trace {
                    from: at,
                    at,
                    started,
                    lifted: false,
                }),
            )
        };
        let spot = Vec3::new(4.0, 0.0, 4.0);
        assert_eq!(
            f.run(
                RtsInput {
                    touch: trace(Vec2::new(500.0, 500.0), true),
                    ..Default::default()
                },
                Some(spot)
            )
            .placed,
            None,
            "a touch only moves it"
        );
        let held = f
            .placing
            .and_then(|p| p.held)
            .expect("left where the finger was");
        assert_eq!(held, f.grid.cell_at(spot));
        // The finger on the confirm button, over the interface: the ghost stays where it was.
        let confirmed = f.run(
            RtsInput {
                touch: trace(Vec2::new(1200.0, 400.0), true),
                over_ui: true,
                confirm: true,
                ..Default::default()
            },
            Some(Vec3::new(-30.0, 0.0, -30.0)),
        );
        let placed = confirmed.placed.expect("put down");
        assert_eq!((placed.kind, placed.cells.width), (5, 2));
        assert!(
            placed.cells.cells().any(|c| c == held),
            "{placed:?} under {held:?}"
        );
        assert_eq!(f.placing, None);
    }

    #[test]
    fn a_line_is_drawn_by_a_drag_and_laid_by_the_confirm_button() {
        let mut f = Fixture::new();
        f.placing = Some(Placing::line(7));
        let from = Vec2::new(10.0, 10.0);
        let trace = |at: Vec2, started: bool| {
            touched(
                None,
                Some(crate::touch::Trace {
                    from,
                    at,
                    started,
                    lifted: false,
                }),
            )
        };
        f.run(
            RtsInput {
                touch: trace(from, true),
                ..Default::default()
            },
            Some(Vec3::new(1.0, 0.0, 1.0)),
        );
        f.run(
            RtsInput {
                touch: trace(Vec2::new(90.0, 10.0), false),
                ..Default::default()
            },
            Some(Vec3::new(9.0, 0.0, 1.0)),
        );
        assert!(f.placing.is_some(), "nothing laid until confirmed");
        let drawn = f.run(
            RtsInput {
                touch: Some(TouchFrame {
                    pan: Vec2::new(5.0, 0.0),
                    ..TouchFrame::default()
                }),
                ..Default::default()
            },
            None,
        );
        assert_eq!(
            drawn.touch.map(|t| t.pan),
            Some(Vec2::ZERO),
            "drawing does not drag the view"
        );
        let laid = f
            .run(
                RtsInput {
                    touch: Some(TouchFrame::default()),
                    confirm: true,
                    over_ui: true,
                    ..Default::default()
                },
                None,
            )
            .laid
            .expect("laid");
        assert_eq!((laid.kind, laid.cells.len()), (7, 5));
        assert!(f.selection.is_empty());
    }

    #[test]
    fn a_line_is_laid_from_press_to_release() {
        let mut f = Fixture::new();
        f.placing = Some(Placing::line(7));
        let start = Some(Vec3::new(1.0, 0.0, 1.0));
        let end = Some(Vec3::new(9.0, 0.0, 1.0));
        let taken = f.grid.cell_at(Vec3::new(5.0, 0.0, 1.0));
        f.grid.set(
            CellRect {
                x: taken.0,
                z: taken.1,
                width: 1,
                depth: 1,
            },
            true,
        );
        let pressed = f.run(
            RtsInput {
                select_pressed: true,
                ..Default::default()
            },
            start,
        );
        assert_eq!(pressed.laid, None, "nothing laid on the press");
        assert!(
            f.placing.is_some_and(|p| p.anchor.is_some()),
            "the line starts where it was pressed"
        );
        let held = f.run(RtsInput::default(), Some(Vec3::new(5.0, 0.0, 1.0)));
        assert_eq!(held.laid, None);
        let released = f.run(
            RtsInput {
                select_released: true,
                ..Default::default()
            },
            end,
        );
        let laid = released.laid.expect("a line");
        assert_eq!(laid.kind, 7);
        assert_eq!(
            laid.cells.len(),
            4,
            "five cells, one taken: {:?}",
            laid.cells
        );
        assert!(laid.cells.iter().all(|c| (c.x, c.z) != taken));
        assert_eq!(f.placing, None, "placing ends");
        assert!(f.selection.is_empty(), "a drag while placing never selects");
    }

    #[test]
    fn placing_confirms_only_on_free_cells_and_shift_keeps_placing() {
        let mut f = Fixture::new();
        f.placing = Some(Placing::new(3, (2, 2)));
        let at = Some(Vec3::new(1.0, 0.0, 1.0));
        let first = f.run(
            RtsInput {
                select_pressed: true,
                shift: true,
                ..Default::default()
            },
            at,
        );
        let cells = first.placed.expect("free ground").cells;
        assert!(f.placing.is_some(), "shift: place another");
        f.grid.set(cells, true);
        let blocked = f.run(
            RtsInput {
                select_pressed: true,
                ..Default::default()
            },
            at,
        );
        assert_eq!(blocked.placed, None, "taken cells");
        assert!(f.selection.is_empty(), "placing clicks never select");
        f.run(
            RtsInput {
                cancel: true,
                ..Default::default()
            },
            None,
        );
        assert_eq!(f.placing, None);
    }

    /// A harbour goes down only on the shore; a house never on the water.
    #[test]
    fn placing_asks_for_the_ground_the_building_needs() {
        let mut f = Fixture::new();
        // The sea east of world x = 2 (cells x ≥ 11 of the 2 m grid centred on the origin).
        f.grid.set_water(
            CellRect {
                x: 11,
                z: 0,
                width: 9,
                depth: 20,
            },
            true,
        );
        let click = |f: &mut Fixture, placing: Placing, x: f32| {
            f.placing = Some(placing);
            f.run(
                RtsInput {
                    select_pressed: true,
                    ..Default::default()
                },
                Some(Vec3::new(x, 0.0, 1.0)),
            )
            .placed
        };
        let (house, harbour) = (
            Placing::new(1, (2, 2)),
            Placing::new(2, (2, 2)).on(Footing::Shore),
        );
        assert_eq!(click(&mut f, house, 2.0), None, "a house half on the water");
        assert!(
            click(&mut f, house, -6.0).is_some(),
            "a house on dry ground"
        );
        assert_eq!(click(&mut f, harbour, -6.0), None, "a harbour inland");
        let on_shore = click(&mut f, harbour, 2.0).expect("a harbour on the shore");
        assert_eq!(
            (on_shore.kind, on_shore.cells.x),
            (2, 10),
            "half on land, half on the water"
        );
        assert_eq!(click(&mut f, harbour, 12.0), None, "a harbour out at sea");
    }

    /// A bridge is dragged from bank to bank and laid as one building cut to the river; released
    /// over the water, nothing is laid.
    #[test]
    fn a_bridge_is_dragged_from_bank_to_bank() {
        let mut f = Fixture::new();
        // A river at world x 0..8 (cells 10..=13 of the 2 m grid centred on the origin).
        f.grid.set_water(
            CellRect {
                x: 10,
                z: 0,
                width: 4,
                depth: 20,
            },
            true,
        );
        let drag = |f: &mut Fixture, to: f32| {
            f.placing = Some(Placing::span(7, 2, 6));
            f.run(
                RtsInput {
                    select_pressed: true,
                    ..Default::default()
                },
                Some(Vec3::new(-7.0, 0.0, 1.0)),
            );
            f.run(
                RtsInput {
                    select_released: true,
                    ..Default::default()
                },
                Some(Vec3::new(to, 0.0, 1.5)),
            )
            .laid
        };
        assert_eq!(drag(&mut f, 4.0), None, "released over the water");
        let laid = drag(&mut f, 14.0).expect("across");
        assert_eq!(laid.kind, 7);
        assert_eq!(
            laid.cells,
            vec![CellRect {
                x: 9,
                z: 10,
                width: 6,
                depth: 2
            }],
            "one building, a dry cell at each end"
        );
        assert_eq!(f.placing, None);
    }

    #[test]
    fn control_groups_store_recall_and_double_tap() {
        let mut f = Fixture::new();
        f.drag(Vec2::new(80.0, 80.0), Vec2::new(150.0, 120.0), false);
        f.run(
            RtsInput {
                digit: Some(1),
                ctrl: true,
                ..Default::default()
            },
            None,
        );
        f.click(Vec2::new(600.0, 600.0), false, 0.0);
        assert!(f.selection.is_empty());

        let once = f.run(
            RtsInput {
                digit: Some(1),
                now: 10.0,
                ..Default::default()
            },
            None,
        );
        assert_eq!(f.selection.entities(), &f.units[..2]);
        assert_eq!(once.recalled, Some((1, false)));
        let twice = f.run(
            RtsInput {
                digit: Some(1),
                now: 10.2,
                ..Default::default()
            },
            None,
        );
        assert_eq!(twice.recalled, Some((1, true)));
    }

    #[test]
    fn presses_over_the_ui_are_not_the_worlds() {
        let mut f = Fixture::new();
        f.run(
            RtsInput {
                pointer: Vec2::new(100.0, 100.0),
                select_pressed: true,
                over_ui: true,
                ..Default::default()
            },
            None,
        );
        let frame = f.run(
            RtsInput {
                pointer: Vec2::new(100.0, 100.0),
                select_released: true,
                ..Default::default()
            },
            None,
        );
        assert!(!frame.selection_changed && f.selection.is_empty());
    }
}
