//! The minimap on the screen: a [`MinimapCanvas`] shown as a UI node's image, the camera's view
//! drawn on it, and clicks on it turned into world points.
//!
//! The picture and the mapping are `gizmo_rts::minimap`'s, pure and tested without a window. This is
//! the half that touches the engine:
//!
//! - **The widget** is a `gizmo-ui` node at a rectangle of the window ([`minimap_spawn`],
//!   [`minimap_place`]) whose image is the canvas — a screen sprite on a node fills its box — so it
//!   is laid out, layered (`ZIndex`) and hidden (`Display::None`) like the rest of the HUD, and,
//!   being a node, it is **interface**: [`rts_frame`](super::rts_frame) asks `pointer_over_ui`, so a
//!   press on the minimap starts no box and a right click on it gives no order on the ground behind
//!   it. The [`Minimap`] resource keeps the canvas.
//! - **Painting** ([`minimap_paint`]) is the game's, a few times a second: the canvas is cleared to
//!   its base and handed over with the world to read.
//! - **The camera's view** is redrawn every frame it moves ([`minimap_show`]): the ground the
//!   window's four corners look at ([`camera_footprint`]), outlined over the last painted picture,
//!   and the pixels sent to the image through `SpriteImageWrites`. A still camera and no new paint
//!   send nothing.
//! - **Input** ([`minimap_input`]): a left press on the minimap, and the drag that follows it, give
//!   the world point under the pointer — for the game to move its camera to; the engine moves no
//!   camera — and a right press gives one for an order. A touch drives the mouse's left button, so a
//!   tap or a drag with a finger is a left click or drag; a finger has no right button.
//!
//! **A minimap that follows and turns:** set [`Minimap::view`] each frame to a [`MinimapView`] round the
//! player with [`camera_heading`] up. The painting stays north up; the picture, the view outline and
//! the clicks all go through the view.
//!
//! **One for each player of a split screen:** [`minimap_add_pane`] shows the same painting through
//! another image, with a view of its own ([`MinimapPane::view`]).
//!
//! The order in a frame:
//!
//! ```no_run
//! # use gizmo::prelude::*;
//! # use gizmo::rts::{minimap_input, minimap_paint, minimap_show, rts_frame};
//! # fn frame(world: &mut World, dt: f32, repaint: bool) {
//! let pointer = minimap_input(world); // where the minimap was clicked, if it was
//! let frame = rts_frame(world, dt); // which ignores presses on the minimap
//! if let Some(at) = pointer.look {
//!     // Move the game's camera to look at `at`.
//! }
//! if repaint {
//!     minimap_paint(world, |canvas, world| { /* tints, fog, icons */ });
//! }
//! minimap_show(world); // after the camera moved: the view outline is this frame's
//! # }
//! ```

use gizmo_core::input::{mouse, Input};
use gizmo_core::window::WindowInfo;
use gizmo_core::{Entity, World};
use gizmo_rts::minimap::{MinimapArea, MinimapCanvas, MinimapView};
use gizmo_ui::{Node, NodeBundle, PositionType, Style, UiRect, Val, ZIndex};

use crate::math::{Vec2, Vec3, Vec4};
use crate::renderer::components::Sprite;
use crate::renderer::sprite::{SpriteError, SpriteFilter, SpriteImageId};
use crate::renderer::sprite_sync::SpriteImageWrites;

/// The minimap's state (a resource [`minimap_spawn`] inserts): the canvas, the node that shows it and
/// the image it is shown through.
pub struct Minimap {
    canvas: MinimapCanvas,
    image: SpriteImageId,
    node: Entity,
    /// The colour the camera's view is outlined in; `None` draws no outline. White by default.
    pub view_colour: Option<[u8; 4]>,
    /// The part of the map shown and which way is up; `None`, the default, the whole map north up.
    /// Set it before [`minimap_input`] and [`minimap_show`]: a click is read against the view as it
    /// is, so against the picture last shown when the view is moved after the input.
    pub view: Option<MinimapView>,
    /// The view last sent.
    sent_view: Option<MinimapView>,
    /// The view outline last sent, in whole canvas pixels — what a camera that has not moved would
    /// draw again.
    shown_view: Option<[(i32, i32); 4]>,
    /// Painted since the pixels were last sent.
    painted: bool,
    /// A left press began on the minimap and is still held.
    dragging: bool,
    /// The pixels last sent (reused for the next).
    out: Vec<u8>,
}

/// What it shows and where, not its pixels.
impl std::fmt::Debug for Minimap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Minimap")
            .field("canvas", &self.canvas)
            .field("image", &self.image)
            .field("node", &self.node)
            .finish_non_exhaustive()
    }
}

impl Minimap {
    /// The canvas, as last painted.
    #[must_use]
    pub fn canvas(&self) -> &MinimapCanvas {
        &self.canvas
    }

    /// The canvas, to set its base ([`MinimapCanvas::set_base`]) — the next [`minimap_paint`] starts
    /// from it.
    #[must_use]
    pub fn canvas_mut(&mut self) -> &mut MinimapCanvas {
        &mut self.canvas
    }

    /// The UI node that shows it: give it a border, raise its `ZIndex`, hide it.
    #[must_use]
    pub fn node(&self) -> Entity {
        self.node
    }

    /// The sprite image it is shown through.
    #[must_use]
    pub fn image(&self) -> SpriteImageId {
        self.image
    }

    /// The pixels last sent to the image — the picture with the view outline, as on screen. Empty
    /// before the first [`minimap_show`] that sent any.
    #[must_use]
    pub fn shown(&self) -> &[u8] {
        &self.out
    }

    /// Whether a left press that began on the minimap is still held: the camera is being dragged.
    #[must_use]
    pub fn dragging(&self) -> bool {
        self.dragging
    }
}

/// Another picture of the minimap's canvas (a component on its UI node, put there by
/// [`minimap_add_pane`]): each player's of a split screen, or a whole map beside a near one. The game
/// paints once ([`minimap_paint`]); each pane shows that through its own view and image. It is looked at
/// only: no camera's view is outlined on it, and [`minimap_input`] does not read it.
#[derive(Debug, Clone, PartialEq)]
pub struct MinimapPane {
    image: SpriteImageId,
    /// The part of the map it shows and which way is up, as [`Minimap::view`].
    pub view: Option<MinimapView>,
    /// The view last sent; `None` before the first.
    sent: Option<Option<MinimapView>>,
}

gizmo_core::impl_component!(MinimapPane);

impl MinimapPane {
    /// The sprite image it is shown through.
    #[must_use]
    pub fn image(&self) -> SpriteImageId {
        self.image
    }
}

/// What the pointer did on the minimap this frame ([`minimap_input`]): world points, on the ground.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct MinimapPointer {
    /// A left press on the minimap, or the drag after it: where to look. Every frame the drag goes
    /// on, at the point under the pointer kept to the map's edge.
    pub look: Option<Vec3>,
    /// A right press on the minimap: where an order goes.
    pub order: Option<Vec3>,
}

/// Loads the image a minimap of `area` is shown through: `width × height` black pixels, sampled
/// linearly. Call it where the game has the renderer (its scene setup) and hand the id to
/// [`minimap_spawn`].
///
/// # Errors
/// As [`Renderer::load_sprite_rgba`](crate::renderer::Renderer::load_sprite_rgba).
pub fn minimap_image(
    renderer: &mut crate::renderer::Renderer,
    area: &MinimapArea,
) -> Result<SpriteImageId, SpriteError> {
    let black = [0, 0, 0, 255].repeat(area.width() as usize * area.height() as usize);
    renderer.load_sprite_rgba(&black, area.width(), area.height(), SpriteFilter::Linear)
}

/// Puts a minimap of `area` on the screen through `image` (from [`minimap_image`]; a headless test
/// passes `SpriteImageId::placeholder`): a UI node with its top-left at `at` and `size` across,
/// layout pixels (the window's, where [`UiScale`](gizmo_ui::UiScale) is 1), over the HUD's layer 0
/// (`ZIndex(10)`), and the [`Minimap`] resource. Returns the node. A second call replaces the first minimap, and removes its panes ([`minimap_add_pane`]).
pub fn minimap_spawn(
    world: &mut World,
    image: SpriteImageId,
    area: MinimapArea,
    at: Vec2,
    size: Vec2,
) -> Entity {
    if let Some(old) = world.remove_resource::<Minimap>() {
        if let Some(e) = world.live(old.node) {
            world.despawn(e);
        }
        let panes: Vec<Entity> = (world.query::<(Entity, &MinimapPane)>().iter())
            .map(|(pane, _)| pane)
            .collect();
        for pane in panes {
            world.despawn(pane);
        }
    }
    let node = picture_node(world, image, at, size);
    world.insert_resource(Minimap {
        canvas: MinimapCanvas::new(area),
        image,
        node,
        view_colour: Some([255; 4]),
        view: None,
        sent_view: None,
        shown_view: None,
        painted: true,
        dragging: false,
        out: Vec::new(),
    });
    node
}

/// Adds a [`MinimapPane`] to the minimap: a UI node as [`minimap_spawn`]'s, at `at` and `size` across,
/// showing the same canvas as `view` has it. `image` is one of its own, from [`minimap_image`] with the
/// minimap's area. Returns the node; [`minimap_place_pane`] moves it, despawning it takes it away.
pub fn minimap_add_pane(
    world: &mut World,
    image: SpriteImageId,
    view: Option<MinimapView>,
    at: Vec2,
    size: Vec2,
) -> Entity {
    let node = picture_node(world, image, at, size);
    world.add_component(
        node,
        MinimapPane {
            image,
            view,
            sent: None,
        },
    );
    node
}

/// A node at `at`, `size` across, with `image` filling it.
fn picture_node(world: &mut World, image: SpriteImageId, at: Vec2, size: Vec2) -> Entity {
    let node = world.spawn_bundle(NodeBundle {
        style: Style {
            position_type: PositionType::Absolute,
            ..Default::default()
        },
        background_color: gizmo_ui::BackgroundColor(Vec4::ZERO),
        ..Default::default()
    });
    world.add_component(node, Sprite::screen(image, size, at));
    world.add_component(node, ZIndex(10));
    minimap_place_pane(world, node, at, size);
    node
}

/// Moves the minimap's node to `at` (top-left), `size` across, layout pixels — after a resize, say;
/// calling it every frame with the same rectangle changes nothing. The picture is stretched to fill
/// the node's box inside its border. Nothing without a minimap.
pub fn minimap_place(world: &mut World, at: Vec2, size: Vec2) {
    if let Some(node) = world.get_resource::<Minimap>().map(|m| m.node) {
        minimap_place_pane(world, node, at, size);
    }
}

/// [`minimap_place`] for a pane ([`minimap_add_pane`]).
pub fn minimap_place_pane(world: &mut World, node: Entity, at: Vec2, size: Vec2) {
    let inset = UiRect::new(Val::Px(at.x), Val::Auto, Val::Px(at.y), Val::Auto);
    let same = world.query::<&Style>().get(node).is_some_and(|s| {
        s.inset == inset && s.width == Val::Px(size.x) && s.height == Val::Px(size.y)
    });
    if same {
        return;
    }
    if let Some(mut style) = world.query_mut::<&mut Style>().get_mut(node) {
        style.inset = inset;
        style.width = Val::Px(size.x);
        style.height = Val::Px(size.y);
    }
}

/// Paints the minimap: the canvas is cleared to its base, then `paint` lays the game's layers over it
/// (tints, the fog, icons — see `gizmo_rts::minimap`) with the world to read; the next
/// [`minimap_show`] sends it. A few times a second is plenty. Nothing without a minimap.
pub fn minimap_paint(world: &mut World, paint: impl FnOnce(&mut MinimapCanvas, &World)) {
    let Some(mut map) = world.remove_resource::<Minimap>() else {
        return;
    };
    map.canvas.clear();
    paint(&mut map.canvas, world);
    map.painted = true;
    world.insert_resource(map);
}

/// The minimap's box on the screen (the node's, inside its border and padding), or `None` before
/// the layout has placed it or while it is hidden.
fn screen_box(world: &World, node: Entity) -> Option<(Vec2, Vec2)> {
    let n = world.query::<&Node>().get(node).copied()?;
    let size = n.content_size();
    (n.visible && size.x > 0.0 && size.y > 0.0).then(|| (n.content_position(), size))
}

/// The ground at world `(x, z)`: on the world's `HeightField` where it has one, else at the
/// [`RtsBindings`](super::RtsBindings)' ground height (0 without them).
fn on_ground(world: &World, at: Vec2) -> Vec3 {
    let height = world
        .get_resource::<crate::terrain::HeightField>()
        .map(|f| f.height_at(at.x, at.y))
        .or_else(|| {
            world
                .get_resource::<super::RtsBindings>()
                .map(|b| b.ground_height)
        })
        .unwrap_or(0.0);
    Vec3::new(at.x, height, at.y)
}

/// Reads this frame's pointer against the minimap — see [`MinimapPointer`]. A press counts when it
/// lands inside the minimap's box; the drag it starts goes on, wherever the pointer goes, until the
/// button is let go. Call it once a frame, before or after [`rts_frame`](super::rts_frame) (which
/// leaves presses on the minimap alone either way). Nothing without a minimap or an [`Input`].
pub fn minimap_input(world: &mut World) -> MinimapPointer {
    let mut out = MinimapPointer::default();
    let Some(mut map) = world.remove_resource::<Minimap>() else {
        return out;
    };
    let read = world.get_resource::<Input>().map(|i| {
        let (x, y) = i.mouse_position();
        (
            Vec2::new(x, y),
            i.is_mouse_button_just_pressed(mouse::LEFT),
            i.is_mouse_button_pressed(mouse::LEFT),
            i.is_mouse_button_just_pressed(mouse::RIGHT),
        )
    });
    if let (Some((pointer, left_pressed, left_held, right_pressed)), Some((at, size))) =
        (read, screen_box(world, map.node))
    {
        let fraction = (pointer - at) / size;
        let area = map.canvas.area();
        let inside = match &map.view {
            Some(view) => view.covers(area, fraction),
            None => fraction.cmpge(Vec2::ZERO).all() && fraction.cmplt(Vec2::ONE).all(),
        };
        let world_at = |f: Vec2| {
            let f = f.clamp(Vec2::ZERO, Vec2::ONE);
            let at = match &map.view {
                // Where the view reaches past the map, the map's edge.
                Some(view) => view
                    .fraction_to_world(area, f)
                    .clamp(area.origin(), area.origin() + area.size()),
                None => area.fraction_to_world(f),
            };
            on_ground(world, at)
        };
        if left_pressed && inside {
            map.dragging = true;
        }
        map.dragging &= left_held;
        if map.dragging {
            out.look = Some(world_at(fraction));
        }
        if right_pressed && inside {
            out.order = Some(world_at(fraction));
        }
    } else {
        map.dragging = false;
    }
    world.insert_resource(map);
    out
}

/// Sends the minimap's picture to its image when it was painted or the camera's view moved since it
/// was last sent: the canvas as [`minimap_paint`] left it, with the camera's view outlined in
/// [`Minimap::view_colour`]. Call it once a frame, after the game has moved its camera. Returns
/// whether it sent. Nothing without a minimap.
///
/// The pixels go through the [`SpriteImageWrites`] resource and reach the image before the next
/// frame is drawn; a write for the minimap still waiting there is replaced, not added to. Its panes
/// ([`MinimapPane`]) are sent the same way, each when it was painted or that pane's view changed.
pub fn minimap_show(world: &mut World) -> bool {
    let Some(mut map) = world.remove_resource::<Minimap>() else {
        return false;
    };
    let area = *map.canvas.area();
    let reach = area.size().length();
    let view = map
        .view_colour
        .and_then(|c| camera_footprint(world, reach).map(|v| (v.map(|p| Vec2::new(p.x, p.z)), c)));
    let whole = view.map(|(v, _)| {
        v.map(|p| match &map.view {
            Some(view) => view.world_to_pixel(&area, p),
            None => area.world_to_pixel(p),
        })
        .map(|p| (p.x.round() as i32, p.y.round() as i32))
    });
    let send = map.painted || whole != map.shown_view || map.view != map.sent_view;
    let mut writes = world
        .remove_resource::<SpriteImageWrites>()
        .unwrap_or_default();
    let mut sent = send;
    for (_, mut pane) in world.query_mut::<(Entity, &mut MinimapPane)>().iter_mut() {
        if !map.painted && pane.sent == Some(pane.view) {
            continue;
        }
        let mut out = Vec::new();
        match &pane.view {
            Some(view) => map.canvas.write_view(view, None, &mut out),
            None => out.extend_from_slice(map.canvas.pixels()),
        }
        queue(&mut writes, pane.image, out);
        pane.sent = Some(pane.view);
        sent = true;
    }
    if send {
        let mut out = std::mem::take(&mut map.out);
        match (&map.view, view) {
            (Some(shown), outline) => map.canvas.write_view(shown, outline, &mut out),
            (None, Some((corners, colour))) => {
                map.canvas.write_with_outline(corners, colour, &mut out)
            }
            (None, None) => {
                out.clear();
                out.extend_from_slice(map.canvas.pixels());
            }
        }
        queue(&mut writes, map.image, out.clone());
        map.out = out;
        map.painted = false;
        map.shown_view = whole;
        map.sent_view = map.view;
    }
    world.insert_resource(writes);
    world.insert_resource(map);
    sent
}

/// Leaves `pixels` for `image`, in place of what still waits for it.
fn queue(writes: &mut SpriteImageWrites, image: SpriteImageId, pixels: Vec<u8>) {
    match writes.0.iter_mut().find(|(of, _)| *of == image) {
        Some((_, pending)) => *pending = pixels,
        None => writes.0.push((image, pixels)),
    }
}

/// The way the camera looks along the ground, world `(x, z)`, one long: what is up the window. The
/// `up` of a [`MinimapView`] that turns with the camera, at any pitch — straight down too. `None`
/// without a camera, or with one rolled on its side.
#[must_use]
pub fn camera_heading(world: &World) -> Option<Vec2> {
    let camera = crate::renderer::components::active_camera(world)?;
    let (_, turn) = crate::pointer::camera_pose(world, camera)?;
    // From its right, which stays level where its forward goes straight down.
    let right = turn * Vec3::X;
    Vec2::new(right.z, -right.x).try_normalize()
}

/// The ground the camera sees: where the rays through the window's four corners — top-left,
/// top-right, bottom-right, bottom-left — meet the ground, on the world's `HeightField` resource
/// where it has one and the ray meets it, else on the plane at the
/// [`RtsBindings`](super::RtsBindings)' ground height (0 without them). What a minimap outlines.
///
/// A corner that looks above the horizon, or meets the ground more than `reach` metres (along the
/// ground) from the camera, is pulled in to `reach` metres from the camera in the direction it looks:
/// a camera tilted up to the sky gives a wide trapezium reaching past the map, not nothing. A minimap
/// passes its map's diagonal. `None` without a camera or a window size.
pub fn camera_footprint(world: &World, reach: f32) -> Option<[Vec3; 4]> {
    let info = world.get_resource::<WindowInfo>()?;
    let (w, h) = (info.width.max(1.0), info.height.max(1.0));
    drop(info);
    let plane = world
        .get_resource::<super::RtsBindings>()
        .map_or(0.0, |b| b.ground_height);
    let field = world.get_resource::<crate::terrain::HeightField>();
    let mut out = [Vec3::ZERO; 4];
    for (corner, point) in out.iter_mut().zip([(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)]) {
        let ray = crate::pointer::screen_ray(world, point)?;
        let (origin, direction) = (Vec3::from(ray.origin), Vec3::from(ray.direction));
        let hit = field
            .as_deref()
            .and_then(|f| crate::pointer::ray_on_heights(&ray, f))
            .or_else(|| {
                ray.intersect_plane(Vec3::new(0.0, plane, 0.0), Vec3::Y)
                    .filter(|_| direction.y < 0.0)
                    .map(|t| Vec3::from(ray.at(t)))
            });
        let flat = |p: Vec3| Vec2::new(p.x - origin.x, p.z - origin.z);
        *corner = match hit {
            Some(p) if flat(p).length() <= reach => p,
            _ => {
                let along = Vec2::new(direction.x, direction.z).normalize_or_zero() * reach;
                Vec3::new(origin.x + along.x, plane, origin.z + along.y)
            }
        };
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bundles::CameraBundle;
    use gizmo_physics_core::components::{GlobalTransform, Transform};
    use gizmo_rts::{Selectable, Selection};

    /// A 400 × 200 minimap at (20, 20) in an 800 × 600 window, of a 200 m × 100 m map centred on
    /// the origin, laid out; a camera 40 m up looking straight down at (30, 0, 10); a unit at the
    /// origin, selected.
    fn scene() -> (World, Entity) {
        let mut world = World::new();
        world.insert_resource(WindowInfo {
            width: 800.0,
            height: 600.0,
        });
        world.insert_resource(Input::new());
        world.spawn_bundle(CameraBundle {
            position: Vec3::new(30.0, 40.0, 10.0),
            yaw: -std::f32::consts::FRAC_PI_2,
            pitch: -std::f32::consts::FRAC_PI_2 + 1e-4,
            primary: true,
            ..Default::default()
        });
        let area = MinimapArea::centred(Vec2::new(200.0, 100.0), 200, 100).unwrap();
        minimap_spawn(
            &mut world,
            SpriteImageId::placeholder(0),
            area,
            Vec2::new(20.0, 20.0),
            Vec2::new(400.0, 200.0),
        );
        layout(&mut world);
        let unit = world.spawn_bundle((
            Transform::new(Vec3::ZERO),
            GlobalTransform::default(),
            Selectable::unit(1, 0.5, 0.0),
        ));
        super::super::rts_setup(&mut world);
        world
            .get_resource_mut::<Selection>()
            .unwrap()
            .apply(&[unit], gizmo_rts::SelectMode::Replace);
        (world, unit)
    }

    fn layout(world: &mut World) {
        let mut s = gizmo_core::system::Schedule::new();
        gizmo_ui::register(world, &mut s);
        s.build();
        s.run(world, 0.0);
    }

    /// One frame: the input as `edit` leaves it, the minimap's input and `rts_frame`.
    fn frame(
        world: &mut World,
        edit: impl FnOnce(&mut Input),
    ) -> (MinimapPointer, gizmo_rts::RtsFrame) {
        edit(&mut world.get_resource_mut::<Input>().unwrap());
        let pointer = minimap_input(world);
        let rts = super::super::rts_frame(world, 1.0 / 60.0);
        world.get_resource_mut::<Input>().unwrap().begin_frame();
        (pointer, rts)
    }

    #[test]
    fn a_click_on_the_minimap_is_a_world_point_and_not_the_worlds_click() {
        let (mut world, unit) = scene();
        // The minimap's middle is the map's middle; its pixel (120, 70) is a quarter across and in.
        let (pointer, rts) = frame(&mut world, |i| {
            i.set_mouse_position(120.0, 70.0);
            i.on_mouse_button_pressed(mouse::LEFT);
        });
        let look = pointer.look.expect("a look");
        assert!(
            look.distance(Vec3::new(-50.0, 0.0, -25.0)) < 1e-3,
            "{look:?}"
        );
        assert!(!rts.selection_changed, "no click on the world");
        // Dragged out of the minimap: still looking, at the map's edge.
        let (pointer, _) = frame(&mut world, |i| i.set_mouse_position(700.0, 70.0));
        assert!(
            pointer
                .look
                .expect("still dragging")
                .distance(Vec3::new(100.0, 0.0, -25.0))
                < 1e-3
        );
        let (pointer, rts) = frame(&mut world, |i| i.on_mouse_button_released(mouse::LEFT));
        assert_eq!(pointer.look, None, "let go");
        assert!(
            !rts.selection_changed
                && world.get_resource::<Selection>().unwrap().entities() == [unit],
            "and no box ended"
        );

        // A right press: an order there, and none from the rules on the ground behind the minimap.
        let (pointer, rts) = frame(&mut world, |i| {
            i.set_mouse_position(220.0, 120.0);
            i.on_mouse_button_pressed(mouse::RIGHT);
        });
        assert!(pointer.order.expect("an order").distance(Vec3::ZERO) < 1e-3);
        assert!(rts.orders.is_empty(), "{:?}", rts.orders);
        frame(&mut world, |i| i.on_mouse_button_released(mouse::RIGHT));

        // Off the minimap the world has its clicks back, and the minimap gives nothing.
        let (pointer, rts) = frame(&mut world, |i| {
            i.set_mouse_position(600.0, 450.0);
            i.on_mouse_button_pressed(mouse::RIGHT);
        });
        assert_eq!(pointer, MinimapPointer::default());
        assert_eq!(rts.orders.len(), 1);
        let (pointer, _) = frame(&mut world, |i| i.on_mouse_button_pressed(mouse::LEFT));
        assert_eq!(pointer.look, None, "a press off the minimap is no drag");
    }

    #[test]
    fn a_tap_works_as_a_click() {
        let (mut world, _) = scene();
        let (pointer, rts) = frame(&mut world, |i| {
            i.on_touch(
                1,
                gizmo_core::input::touch::TouchPhase::Started,
                320.0,
                170.0,
            )
        });
        assert!(
            pointer
                .look
                .expect("a tap looks")
                .distance(Vec3::new(50.0, 0.0, 25.0))
                < 1e-3
        );
        assert!(!rts.selection_changed);
    }

    #[test]
    fn the_view_outline_follows_the_camera_and_is_sent_only_when_it_moves() {
        let (mut world, _) = scene();
        let footprint = camera_footprint(&world, 1000.0).unwrap();
        // Straight down from 40 m with the default 60° (vertical) field of view, 4:3.
        let centre = footprint.iter().copied().sum::<Vec3>() / 4.0;
        assert!(
            centre.distance(Vec3::new(30.0, 0.0, 10.0)) < 0.1,
            "{centre:?}"
        );
        assert!(
            footprint[0].x < footprint[1].x && footprint[0].z < footprint[3].z,
            "top-left, top-right, bottom-right, bottom-left: {footprint:?}"
        );
        assert!(minimap_show(&mut world), "the first picture");
        assert!(!minimap_show(&mut world), "nothing moved");
        let writes = |w: &World| w.get_resource::<SpriteImageWrites>().unwrap().0.len();
        assert_eq!(writes(&world), 1);
        let lit = |w: &World, x: u32, y: u32| {
            w.get_resource::<Minimap>().unwrap().shown()[((y * 200 + x) * 4) as usize] == 255
        };
        // The camera's footprint's top edge, on the canvas: z = 10 - h, x = 30 → pixel (130, ~).
        let top = area_pixel(footprint[0].z);
        assert!(lit(&world, 130, top), "outlined at row {top}");
        let camera = crate::renderer::components::active_camera(&world).unwrap();
        let camera = world.live(camera).unwrap();
        world
            .query_mut::<&mut Transform>()
            .get_mut(camera)
            .unwrap()
            .position = Vec3::new(-30.0, 40.0, 10.0);
        assert!(minimap_show(&mut world), "moved");
        assert_eq!(writes(&world), 1, "the waiting write replaced");
        assert!(!lit(&world, 130, top) && lit(&world, 70, top), "followed");
        minimap_paint(&mut world, |canvas, _| {
            canvas.icon(Vec2::ZERO, 3, [9, 9, 9, 255])
        });
        assert!(minimap_show(&mut world), "painted");
    }

    /// Turned with the camera round a point: a click, the picture and the outline all agree with what
    /// the camera sees — what is up the window is up the minimap — and a turn alone is sent.
    #[test]
    fn a_minimap_that_turns_with_the_camera_shows_and_reads_the_same_ground() {
        for pitch in [-0.4f32, -1.2, -std::f32::consts::FRAC_PI_2 + 1e-4] {
            for yaw in [0.0f32, 1.0, 2.5, -2.0] {
                let (mut world, _) = scene();
                let camera = crate::renderer::components::active_camera(&world).unwrap();
                let turn = crate::renderer::components::Camera::rotation_from(yaw, pitch);
                let camera = world.live(camera).unwrap();
                world
                    .query_mut::<&mut Transform>()
                    .get_mut(camera)
                    .unwrap()
                    .rotation = turn;
                let up = camera_heading(&world).unwrap();
                // Up the window, on the ground: from the middle of its bottom edge to its centre.
                let on = |y: f32| {
                    let ray = crate::pointer::screen_ray(&world, (400.0, y)).unwrap();
                    let t = ray.intersect_plane(Vec3::ZERO, Vec3::Y).unwrap();
                    let p = Vec3::from(ray.at(t));
                    Vec2::new(p.x, p.z)
                };
                let ahead = (on(300.0) - on(600.0)).normalize();
                assert!(up.distance(ahead) < 1e-2, "{yaw} {pitch}: {up} {ahead}");

                let centre = Vec2::new(10.0, 5.0);
                let view = MinimapView::new(centre, 80.0, up).unwrap();
                minimap_show(&mut world);
                world.get_resource_mut::<Minimap>().unwrap().view = Some(view);
                assert!(minimap_show(&mut world), "the view changed");
                assert!(!minimap_show(&mut world), "and did not again");
                // 50 window pixels above the minimap's middle: 25 of the canvas's, 10 m ahead.
                let (pointer, _) = frame(&mut world, |i| {
                    i.set_mouse_position(220.0, 70.0);
                    i.on_mouse_button_pressed(mouse::LEFT);
                });
                let look = pointer.look.unwrap();
                let want = centre + up * 10.0;
                assert!(
                    Vec2::new(look.x, look.z).distance(want) < 1e-3,
                    "{yaw} {pitch}: {look} {want}"
                );
            }
        }
    }

    /// A pane shows the same painting through a view of its own, is sent when either changes and only
    /// then, and goes with the minimap it is of.
    #[test]
    fn a_pane_shows_the_same_painting_through_its_own_view() {
        let (mut world, _) = scene();
        let north = MinimapView::new(Vec2::ZERO, 200.0, Vec2::new(0.0, -1.0)).unwrap();
        let south = MinimapView::new(Vec2::ZERO, 200.0, Vec2::new(0.0, 1.0)).unwrap();
        let panes = [(1, north), (2, south)].map(|(n, view)| {
            let image = SpriteImageId::placeholder(n);
            let (at, size) = (Vec2::new(500.0, 20.0), Vec2::new(200.0, 100.0));
            minimap_add_pane(&mut world, image, Some(view), at, size)
        });
        let red = [255, 0, 0, 255];
        minimap_paint(&mut world, |canvas, _| {
            canvas.icon(Vec2::new(50.0, 0.0), 9, red)
        });
        assert!(minimap_show(&mut world));
        let red_at = |w: &World, n: u32, x: usize| {
            let writes = w.get_resource::<SpriteImageWrites>().unwrap();
            let image = SpriteImageId::placeholder(n);
            let (_, pixels) = writes.0.iter().find(|(i, _)| *i == image).unwrap();
            pixels[(50 * 200 + x) * 4..][..4] == red
        };
        // East is right with north up and left with south up.
        assert!(red_at(&world, 1, 150) && !red_at(&world, 1, 50));
        assert!(red_at(&world, 2, 50) && !red_at(&world, 2, 150));
        assert!(!minimap_show(&mut world), "nothing changed");
        world
            .query_mut::<&mut MinimapPane>()
            .get_mut(panes[0])
            .unwrap()
            .view = Some(south);
        assert!(minimap_show(&mut world), "a pane turned");
        assert!(red_at(&world, 1, 50));

        let area = *world.get_resource::<Minimap>().unwrap().canvas().area();
        let image = SpriteImageId::placeholder(0);
        minimap_spawn(&mut world, image, area, Vec2::ZERO, Vec2::ONE);
        assert!(panes.iter().all(|&pane| !world.is_alive(pane)));
    }

    fn area_pixel(z: f32) -> u32 {
        (z + 50.0).floor() as u32
    }

    /// Tilted up to the horizon, the far corners never meet the ground: they are pulled in to the
    /// reach along the way they look.
    #[test]
    fn corners_above_the_horizon_are_pulled_in_to_the_reach() {
        let mut world = World::new();
        world.insert_resource(WindowInfo {
            width: 800.0,
            height: 600.0,
        });
        world.spawn_bundle(CameraBundle {
            position: Vec3::new(0.0, 20.0, 0.0),
            yaw: -std::f32::consts::FRAC_PI_2,
            pitch: -0.1,
            primary: true,
            ..Default::default()
        });
        let f = camera_footprint(&world, 300.0).unwrap();
        for p in &f[..2] {
            // From the ray's origin on the near plane, a few centimetres from the camera's.
            assert!(
                (Vec2::new(p.x, p.z).length() - 300.0).abs() < 0.2 && p.z < 0.0 && p.y == 0.0,
                "{p:?}"
            );
        }
        for p in &f[2..] {
            assert!(
                Vec2::new(p.x, p.z).length() < 300.0 && p.z < 0.0,
                "the near corners meet the ground: {p:?}"
            );
        }
    }
}
