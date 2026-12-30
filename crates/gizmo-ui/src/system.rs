use crate::components::{Node, Style, Val};
use crate::layout::UiContext;
use gizmo_core::component::{Children, Parent};
use gizmo_core::query::Query;
use gizmo_core::system::{Res, ResMut};
use gizmo_core::window::WindowInfo;
use gizmo_core::Entity;

/// Where a root node goes in the window: the origin, unless it is
/// [`PositionType::Absolute`](crate::components::PositionType::Absolute) — then its `left`/`top`
/// (or, when those are `Auto`, its `right`/`bottom` measured from the far edge), in pixels or as a
/// percentage of the window, and its margins as CSS has them for an absolute box: added to the inset they
/// are beside, and with both insets of an axis set, `Auto` ones share what is left, so `inset: 0` with
/// `margin: Auto` and a size is the middle of the window.
///
/// Before this an absolutely-positioned root ignored its `inset` and sat at the top-left like
/// every other root, so a dialog or a HUD corner panel could not be placed (`ui_layout`'s window,
/// 2026-11-02).
fn root_origin(
    style: &Style,
    size: gizmo_math::Vec2,
    window: gizmo_math::Vec2,
) -> gizmo_math::Vec2 {
    if style.position_type != crate::components::PositionType::Absolute {
        return gizmo_math::Vec2::ZERO;
    }
    let (inset, margin) = (style.inset, style.margin);
    let axis = |sides: [Val; 2], margins: [Val; 2], extent: f32, own: f32| {
        let [near, far] = sides.map(|v| resolve(v, extent));
        let auto = margins.map(|v| v == Val::Auto);
        // (a margin in percent is of the width on every side, as in CSS)
        let [before, after] = margins.map(|v| resolve(v, window.x).unwrap_or(0.0));
        match (near, far) {
            (Some(near), Some(far)) => {
                let free = extent - near - far - own - before - after;
                near + before
                    + match auto {
                        [true, true] => free.max(0.0) * 0.5,
                        [true, false] => free,
                        _ => 0.0,
                    }
            }
            (None, Some(far)) => extent - far - own - after,
            (near, None) => near.unwrap_or(0.0) + before,
        }
    };
    gizmo_math::Vec2::new(
        axis(
            [inset.left, inset.right],
            [margin.left, margin.right],
            window.x,
            size.x,
        ),
        axis(
            [inset.top, inset.bottom],
            [margin.top, margin.bottom],
            window.y,
            size.y,
        ),
    )
}

/// `v` in layout pixels, a percentage of `extent`; `None` for `Auto`.
fn resolve(v: Val, extent: f32) -> Option<f32> {
    match v {
        Val::Px(p) => Some(p),
        Val::Percent(p) => Some(p / 100.0 * extent),
        _ => None,
    }
}

/// An absolutely positioned root with both insets of an axis set and that axis's size `Auto`
/// spans the window between them, as an absolute box does inside a parent (CSS, and taffy for
/// every node but the root). taffy lays a root out with no containing block, so its insets never
/// sized it: `top: 0, bottom: 0` with no height came out **0 px tall** — a touch button meant to
/// cover half the screen covered none of it (`pinbol`, 2026-11-05). `root_origin` already placed
/// such a root by its insets; this gives it the size the same insets imply.
fn stretched_root(style: &Style, window: gizmo_math::Vec2) -> Style {
    let (inset, margin) = (style.inset, style.margin);
    let span = |size: Val, sides: [Val; 2], margins: [Val; 2], extent: f32| {
        let [Some(near), Some(far)] = sides.map(|v| resolve(v, extent)) else {
            return size;
        };
        if size != Val::Auto {
            return size;
        }
        let [before, after] = margins.map(|v| resolve(v, window.x).unwrap_or(0.0));
        Val::Px((extent - near - far - before - after).max(0.0))
    };
    Style {
        width: span(
            style.width,
            [inset.left, inset.right],
            [margin.left, margin.right],
            window.x,
        ),
        height: span(
            style.height,
            [inset.top, inset.bottom],
            [margin.top, margin.bottom],
            window.y,
        ),
        ..*style
    }
}

/// The part of the window a root is laid out in, in layout pixels: `origin` is its top-left corner.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Room {
    origin: gizmo_math::Vec2,
    size: gizmo_math::Vec2,
}

impl Room {
    /// The whole window.
    fn window(window: gizmo_math::Vec2) -> Room {
        Room {
            origin: gizmo_math::Vec2::ZERO,
            size: window,
        }
    }

    /// The window less what `area` covers (frame pixels; `scale` frame pixels per layout pixel). A safe
    /// area wider than the window leaves an empty room, not a negative one.
    fn safe(window: gizmo_math::Vec2, area: &gizmo_core::window::SafeArea, scale: f32) -> Room {
        let k = 1.0 / scale.max(1e-3);
        let near = gizmo_math::Vec2::new(area.left.max(0.0), area.top.max(0.0)) * k;
        let far = gizmo_math::Vec2::new(area.right.max(0.0), area.bottom.max(0.0)) * k;
        let origin = near.min(window);
        Room {
            origin,
            size: (window - origin - far).max(gizmo_math::Vec2::ZERO),
        }
    }
}

/// The nodes [`ui_content_system`] last measured, so one it stops measuring loses its size.
#[derive(Default)]
pub(crate) struct MeasuredContent(rustc_hash::FxHashSet<Entity>);

/// Asks the world's [`ContentMeasure`](crate::ContentMeasure), if any, about every node with a
/// [`Style`] and writes the answers as [`ContentSize`](crate::ContentSize) — just before
/// [`ui_layout_system`], in the same frame. Writes only what changed.
pub fn ui_content_system(world: &mut gizmo_core::World) {
    use crate::components::{ContentMeasure, ContentSize};
    let Some(measure) = world.get_resource::<ContentMeasure>().map(|m| m.0.clone()) else {
        return;
    };
    let nodes: Vec<Entity> = world
        .query::<(Entity, &Style)>()
        .iter()
        .map(|(e, _)| e)
        .collect();
    let mut measured = world
        .remove_resource::<MeasuredContent>()
        .unwrap_or_default();
    let mut now = rustc_hash::FxHashSet::default();
    let mut writes = Vec::new();
    for e in nodes {
        if let Some(size) = measure(world, e) {
            now.insert(e);
            if world.query::<&ContentSize>().get(e).map(|c| c.0) != Some(size) {
                writes.push((e, size));
            }
        }
    }
    for &gone in measured.0.difference(&now) {
        if world.is_alive(gone) && world.query::<&ContentSize>().get(gone).is_some() {
            world.remove_component::<ContentSize>(gone);
        }
    }
    for (e, size) in writes {
        world.add_component(e, ContentSize(size));
    }
    measured.0 = now;
    world.insert_resource(measured);
}

/// Whether `entity`'s laid-out children, `kids`, reach past the bottom of its padding box — what a
/// classic scrollbar shows for. Layout pixels.
fn overflows_y(ctx: &UiContext, entity: Entity, kids: &[Entity]) -> bool {
    let Some((size, _)) = ctx.relative_layout(entity) else {
        return false;
    };
    let reach = kids
        .iter()
        .filter_map(|&k| ctx.margin_end(k))
        .fold(0.0f32, |m, e| m.max(e.y));
    reach + ctx.inner_end(entity).y - size.y > 0.01
}

/// System that syncs UI entities into the layout tree, computes layout for each
/// root, and writes the results back into the [`Node`] components.
///
/// No `taffy` type is named here: the tree lives behind [`UiContext`], which is
/// the crate's only boundary with the layout engine.
pub fn ui_layout_system(
    mut ctx: ResMut<UiContext>,
    window: Res<WindowInfo>,
    styles: Query<(Entity, &Style)>,
    parents: Query<&Parent>,
    children: Query<&Children>,
    mut nodes: Query<&mut Node>,
    mut scrolls: Query<&mut crate::components::Scroll>,
    contents: Query<&crate::components::ContentSize>,
    scale: Option<ResMut<crate::scale::UiScale>>,
    moved: Query<&crate::animate::UiTransform>,
    display: Option<Res<gizmo_core::window::DisplayScale>>,
    (safe_area, safe_roots): (
        Option<Res<gizmo_core::window::SafeArea>>,
        Query<&crate::components::SafeAreaRoot>,
    ),
) {
    // Track the real (resized) window size so root layout uses the actual available
    // space instead of the construction-time default (which was never updated).
    //
    // In *layout* pixels: the window divided by the `UiScale`. Every `Val::Px` is a layout pixel,
    // so dividing the space once here and multiplying each box once on the way out (step 5)
    // scales them all without touching a single `Style`.
    let window_px = gizmo_math::Vec2::new(window.width, window.height);
    let density = display.map_or(1.0, |d| d.get());
    let s = match scale {
        Some(mut scale) => {
            let f = scale.factor_for(window_px);
            if scale.factor() != f {
                scale.set_factor(f);
            }
            scale.on_display(density)
        }
        None => density,
    };
    ctx.window_size = window_px / s;
    // (the room a root is laid out in: the window, or for a `SafeAreaRoot` the safe part of it)
    let whole = Room::window(ctx.window_size);
    let safe = safe_area
        .as_deref()
        .map_or(whole, |a| Room::safe(ctx.window_size, a, s));
    let room = |e: Entity| {
        if safe_roots.get(e).is_some() {
            safe
        } else {
            whole
        }
    };
    let mut current_entities = rustc_hash::FxHashSet::default();

    // 1. Ensure every entity with a Style has a layout node carrying that style.
    //    A child of a `Scroll` node never shrinks to fit it: overflowing is the point, and with
    //    flexbox's default `flex_shrink: 1` five 40 px rows in a 100 px list would come out
    //    20 px tall and there would be nothing to scroll. (CSS has the same trap and makes you
    //    write `flex-shrink: 0`; a list that has to be told not to squash its rows is no list.)
    for (entity, style) in styles.iter() {
        current_entities.insert(entity);
        // (`get_mut` only to ask: a `Mut` marks a change on write, not on fetch.)
        let in_scroll = match parents.get(entity) {
            Some(p) => scrolls.get_mut(p.0).is_some(),
            None => false,
        };
        if in_scroll && style.flex_shrink != 0.0 {
            ctx.sync_style(
                entity,
                &Style {
                    flex_shrink: 0.0,
                    ..*style
                },
            );
        } else if parents.get(entity).is_none()
            && style.position_type == crate::components::PositionType::Absolute
        {
            let stretched = stretched_root(style, room(entity).size);
            ctx.sync_style(entity, &stretched);
        } else {
            ctx.sync_style(entity, style);
        }
    }

    for (entity, _) in styles.iter() {
        ctx.sync_content(entity, contents.get(entity).map(|c| c.0));
    }
    // A classic scrollbar takes its room while it shows (as the last layout decided; step 4 decides
    // again).
    for (entity, _) in styles.iter() {
        // (`get_mut` only to read: see step 1)
        if let Some(scroll) = scrolls.get_mut(entity) {
            if let Some(bar) = scroll.bar {
                ctx.sync_scrollbar(
                    entity,
                    Some(if scroll.bar_shown() { bar.width } else { 0.0 }),
                );
            }
        }
    }

    // 2. Reclaim the layout nodes of entities that lost their Style (or died).
    ctx.retain_entities(&current_entities);

    // 3. Decide the roots, then mirror the ECS hierarchy into the layout tree from them
    //    downward — CYCLE-SAFELY.
    //
    // A root is any node without a Parent, or without a parent that has a Style.
    // Technically we should check if the parent also has a Style.
    // For simplicity, we assume the ECS hierarchy accurately represents the UI tree.
    let roots: Vec<Entity> = current_entities
        .iter()
        .copied()
        .filter(|&entity| parents.get(entity).is_none())
        .collect();

    // This pass used to hand every `Children` list to the layout engine verbatim, and a
    // `Children` loop reaching a root was then an ABORT rather than a hang: the recursion is
    // taffy's, inside `compute_root_layout` below, and nothing between the component and that
    // call checks for a cycle. `add_child` refuses to build one, but `Children` is an ordinary
    // component that `add_component` writes directly and that scene loading writes verbatim
    // out of a file. The write-back walk at the bottom of this function has carried a
    // `visited` set against exactly this since it was written; this pass, thirty lines above
    // it, had none.
    //
    // Descending from the roots with one shared `mirrored` set is what drops the back-edge:
    // an entity is given a parent by whoever reaches it first, so the edge that would close
    // the loop is simply never mirrored, and a diamond's shared child lands under one parent
    // instead of being reparented by whichever list was iterated last.
    //
    // Style'd entities no root reaches are CLEARED rather than left alone. Layout nodes
    // outlive a frame, so a child list mirrored before the cycle appeared would otherwise stay
    // in the tree and put it straight back.
    //
    // ONLY A TRACKED ENTITY MAY CLAIM A CHILD. `set_children` is a no-op for a parent with no
    // layout node (`UiContext::set_children` returns early), so letting an untracked entity
    // claim one would attach nothing while permanently taking that child away from a styled
    // parent that could actually hold it — the child would end the frame parented to nothing,
    // never laid out, and its `Node` overwritten from taffy's zero default. That is reachable
    // whenever an unstyled entity's `Children` happens to name a UI entity, which a scene file
    // is free to say. Before this pass descended the graph it could not happen: the loop was
    // over `styles.iter()`, so only a styled entity ever wrote a child list.
    let mut mirrored: rustc_hash::FxHashSet<Entity> = roots.iter().copied().collect();
    // The adjacency the mirror actually handed taffy, pruned exactly as taffy received it.
    // Step 5 walks THIS rather than `Children` — see the comment there for why the two must
    // not be allowed to disagree.
    let mut mirrored_children: rustc_hash::FxHashMap<Entity, Vec<Entity>> =
        rustc_hash::FxHashMap::default();
    let mut to_mirror = roots.clone();
    while let Some(entity) = to_mirror.pop() {
        if !ctx.is_tracked(entity) {
            continue;
        }
        let kids: Vec<Entity> = match children.get(entity) {
            Some(children_comp) => children_comp
                .0
                .iter()
                .filter_map(|&child| children.live(child))
                .filter(|&child| ctx.is_tracked(child) && mirrored.insert(child))
                .collect(),
            None => Vec::new(),
        };
        ctx.set_children(entity, &kids);
        to_mirror.extend(kids.iter().copied());
        mirrored_children.insert(entity, kids);
    }
    for (entity, _) in styles.iter() {
        if !mirrored.contains(&entity) {
            ctx.set_children(entity, &[]);
        }
    }

    // 4. Compute layout for roots.
    for &root in &roots {
        ctx.compute_root_layout_in(root, room(root).size);
    }
    // A classic scrollbar shows when its content overflows, as a browser's `overflow: auto` decides:
    // laid out without the bar, and again with it if the content overflows — and kept when the
    // content, narrower beside it, then fits (taking it away would overflow again). At most two
    // more passes; each only when a bar appears or goes.
    let mut decided: rustc_hash::FxHashSet<Entity> = rustc_hash::FxHashSet::default();
    for _ in 0..2 {
        let mut changed = false;
        for (&entity, kids) in &mirrored_children {
            let Some(mut scroll) = scrolls.get_mut(entity) else {
                continue;
            };
            let Some(bar) = scroll.bar else { continue };
            let overflows = overflows_y(&ctx, entity, kids);
            let shown = scroll.bar_shown();
            // Overflowing without it: it shows (also when that is putting it back). Fitting beside it, and
            // not decided this frame: it goes, to be tried without.
            let want = if !shown && overflows {
                true
            } else if shown && !overflows && !decided.contains(&entity) {
                false
            } else {
                continue;
            };
            decided.insert(entity);
            scroll.set_bar(want);
            ctx.sync_scrollbar(entity, Some(if want { bar.width } else { 0.0 }));
            changed = true;
        }
        if !changed {
            break;
        }
        for &root in &roots {
            ctx.compute_root_layout_in(root, room(root).size);
        }
    }

    // 5. Write back ABSOLUTE layout positions. The layout engine's location is
    //    PARENT-RELATIVE, but `Node.position` is documented (and hit-tested in
    //    `ui_interaction_system`) as ABSOLUTE window coordinates. Walk each root's
    //    subtree top-down, accumulating ancestor offsets, so a child laid out at
    //    parent-offset (10,10) under a root at (500,500) gets Node.position
    //    (510,510) — not (10,10) (which would hit-test at the window corner).
    //
    //    IT WALKS THE MIRRORED TREE, NOT `Children`. `local` is measured by taffy against the
    //    node taffy considers this one's parent, so adding it to any OTHER ancestor's origin
    //    produces a `Node.position` that is simply wrong — and `Node.position` is what
    //    `ui_interaction_system` hit-tests, so the box a user can click stops matching the box
    //    they can see. Reading `Children` here made that reliable rather than lucky once step 3
    //    started pruning: step 3 claims a shared child at PUSH time (shallowest reacher wins)
    //    while this walk dedups at POP time, so on `R.Children = [B, A]` with `A.Children = [B]`
    //    the mirror gives B to R and this walk would give B the origin of A.
    // A root sits at the window's top-left — unless it is positioned absolutely, in which case
    // its `inset` places it in the window (taffy always puts the root it lays out at the origin,
    // so this is the one place that can). A `SafeAreaRoot` is placed so in the window's safe part.
    // Each entry carries whether the parent is shown: a `Display::None` node hides its subtree,
    // which taffy does not lay out (its boxes keep whatever they held, the window's corner for
    // one never shown), and `Node::visible` is how the draw and the hit tests know.
    let shown = |e: Entity| {
        styles
            .get(e)
            .is_none_or(|(_, style)| style.display != crate::components::Display::None)
    };
    // Each entry also carries what its ancestors' `UiTransform::scale`s do to a layout point: `k * p + t`.
    let mut stack: Vec<(Entity, gizmo_math::Vec2, bool, (f32, gizmo_math::Vec2))> = roots
        .iter()
        .map(|&e| {
            // (`root_origin` places a root, whatever offset taffy gives it: taffy 0.16 moves an absolute
            // root by its near insets itself, which counted twice)
            let origin = match (styles.get(e), ctx.relative_layout(e)) {
                (Some((_, style)), Some((size, local))) => {
                    let room = room(e);
                    room.origin + root_origin(style, size, room.size) - local
                }
                _ => gizmo_math::Vec2::ZERO,
            };
            (e, origin, true, (1.0, gizmo_math::Vec2::ZERO))
        })
        .collect();
    while let Some((entity, parent_origin, parent_visible, (pk, pt))) = stack.pop() {
        let visible = parent_visible && shown(entity);
        let Some((size, local)) = ctx.relative_layout(entity) else {
            continue;
        };
        // A `UiTransform` moves the box after layout, and its children with it; its scale grows them all
        // about the box's centre, on top of what its ancestors' do.
        let own = moved.get(entity);
        let abs = parent_origin + local + own.map_or(gizmo_math::Vec2::ZERO, |t| t.translation);
        let ko = own.map_or(1.0, |t| {
            if t.scale.is_finite() {
                t.scale.max(0.0)
            } else {
                1.0
            }
        });
        let centre = abs + size * 0.5;
        let (k, t) = (pk * ko, pt + centre * (pk * (1.0 - ko)));
        if let Some(mut node) = nodes.get_mut(entity) {
            // Each field only when it moved, as below: writing it marked every node changed every frame, and
            // the render world copied the whole UI again each time (a phone's HUD, 2026-12-01).
            let (size, position) = (size * (k * s), (abs * k + t) * s);
            if node.size != size {
                node.size = size;
            }
            if node.position != position {
                node.position = position;
            }
            let inset = ctx.insets(entity) * (k * s);
            if node.inset != inset {
                node.inset = inset;
            }
            let border = ctx.borders(entity) * (k * s);
            if node.border != border {
                node.border = border;
            }
            if node.scale != k {
                node.scale = k;
            }
            if node.visible != visible {
                node.visible = visible;
            }
        }
        // No `visited` set: the mirror gives every node exactly one parent and never names a
        // root as anyone's child, so `mirrored_children` is a forest by construction and this
        // walk cannot revisit. The cycle guard that used to live here has moved to the pass
        // that builds the tree, which is the only place it can also keep taffy's own recursion
        // (inside `compute_root_layout`, thirty lines above) off the back-edge.
        if let Some(kids) = mirrored_children.get(&entity) {
            // A scrolling node moves its children by its offset, which is first clamped to how
            // far they reach past its box.
            let mut origin = abs;
            if let Some(mut scroll) = scrolls.get_mut(entity) {
                // (to each child's margin box: a last row's bottom margin stays below it at the end)
                let reach = kids
                    .iter()
                    .filter_map(|&k| ctx.margin_end(k))
                    .fold(gizmo_math::Vec2::ZERO, |m, e| m.max(e));
                // The offset is in window pixels (it is moved by wheels, fingers and thumbs, which
                // live there); the layout is in layout pixels.
                let max = (reach + ctx.inner_end(entity) - size).max(gizmo_math::Vec2::ZERO) * s;
                // Only write when something moves, so `Changed<Scroll>` means a real change.
                if scroll.max_offset() != max
                    || scroll.offset != scroll.offset.clamp(gizmo_math::Vec2::ZERO, max)
                {
                    scroll.fit(max);
                }
                origin = abs - scroll.offset / s;
                // (the shown classic bar's width, in window pixels: what its thumb is drawn and dragged by)
                let px = scroll
                    .bar
                    .filter(|_| scroll.bar_shown())
                    .map_or(0.0, |b| b.width * k * s);
                if scroll.bar_px() != px {
                    scroll.set_bar_px(px);
                }
            }
            for &child_id in kids {
                stack.push((child_id, origin, visible, (k, t)));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::components::{Interaction, Node, Style, UiRect, Val};
    use crate::layout::UiContext;
    use gizmo_core::component::{Children, Parent};
    use gizmo_core::entity::Entity;
    use gizmo_core::input::Input;
    use gizmo_core::system::Schedule;
    use gizmo_core::window::WindowInfo;
    use gizmo_core::world::World;
    use gizmo_math::Vec2;

    /// Builds a world with the UI systems registered exactly the way production
    /// does (via `crate::register`), plus the hierarchy component types and an
    /// `Input` resource the interaction system needs.
    fn make_world() -> (World, Schedule) {
        let mut world = World::new();
        let mut schedule = Schedule::new();
        crate::register(&mut world, &mut schedule);
        // The layout system queries Parent/Children; register them so the queries
        // resolve. `register_component_type` is idempotent, so this is safe even
        // if a future `register` starts registering them itself.
        world.register_component_type::<Parent>();
        world.register_component_type::<Children>();
        // register() does not insert an Input; the interaction system is skipped
        // without it, so provide one.
        world.insert_resource(Input::new());
        (world, schedule)
    }

    fn set_window(world: &mut World, w: f32, h: f32) {
        let mut info = world.get_resource_mut::<WindowInfo>().unwrap();
        *info = WindowInfo::new(w, h);
    }

    fn sized_style(w: f32, h: f32) -> Style {
        Style {
            width: Val::Px(w),
            height: Val::Px(h),
            ..Default::default()
        }
    }

    /// A container that stacks its children vertically, so a sibling's offset is readable.
    fn column_style(w: f32, h: f32) -> Style {
        Style {
            width: Val::Px(w),
            height: Val::Px(h),
            flex_direction: crate::components::FlexDirection::Column,
            ..Default::default()
        }
    }

    /// Style with an explicit size and left/top padding (right/bottom zero).
    fn padded_style(w: f32, h: f32, pad_left: f32, pad_top: f32) -> Style {
        Style {
            width: Val::Px(w),
            height: Val::Px(h),
            padding: UiRect::new(Val::Px(pad_left), Val::ZERO, Val::Px(pad_top), Val::ZERO),
            ..Default::default()
        }
    }

    fn node_of(world: &World, e: Entity) -> Node {
        *world.query::<&Node>().get(e).unwrap()
    }

    /// **A node says how far in its content starts**: its padding and border, each side, scaled as
    /// its box is — which is where a `Text` on it is placed (`Node::content_position`).
    /// A UI that did not move marks no `Node` changed: the render world copies what `Changed<Node>` names, and
    /// every node written each frame was the whole UI copied each frame. One that moved is marked.
    #[test]
    fn a_layout_that_did_not_move_marks_no_node_changed() {
        let (mut world, mut schedule) = make_world();
        set_window(&mut world, 800.0, 600.0);
        let boxed = |w: f32| Style {
            width: Val::Px(w),
            height: Val::Px(50.0),
            ..Default::default()
        };
        let parent = world.spawn_bundle(crate::NodeBundle {
            style: boxed(300.0),
            ..Default::default()
        });
        let child = world.spawn_bundle(crate::NodeBundle {
            style: boxed(100.0),
            ..Default::default()
        });
        gizmo_core::hierarchy::HierarchyExt::add_child(&mut world, parent, child);
        schedule.run(&mut world, 0.016);
        let changed_during = |world: &mut World, schedule: &mut Schedule| -> Vec<Entity> {
            let since = world.tick;
            schedule.run(world, 0.016);
            let mut v: Vec<Entity> = world
                .query_since::<Entity, gizmo_core::query::Changed<Node>>(since)
                .iter()
                .collect();
            v.sort_unstable();
            v
        };
        assert_eq!(
            changed_during(&mut world, &mut schedule),
            vec![],
            "nothing moved"
        );
        world
            .query_mut::<&mut Style>()
            .get_mut(child)
            .unwrap()
            .width = Val::Px(120.0);
        assert_eq!(
            changed_during(&mut world, &mut schedule),
            vec![child],
            "the child grew"
        );
    }

    #[test]
    fn a_node_carries_its_padding_and_border_as_its_inset() {
        let (mut world, mut schedule) = make_world();
        set_window(&mut world, 800.0, 600.0);
        let style = Style {
            width: Val::Px(100.0),
            height: Val::Px(50.0),
            padding: UiRect::new(Val::Px(6.0), Val::Px(2.0), Val::Px(3.0), Val::Px(4.0)),
            border: UiRect::all(Val::Px(1.0)),
            ..Default::default()
        };
        let e = world.spawn_bundle(crate::NodeBundle {
            style,
            ..Default::default()
        });
        schedule.run(&mut world, 0.016);
        let n = node_of(&world, e);
        assert_eq!(n.inset, gizmo_math::Vec4::new(7.0, 4.0, 3.0, 5.0));
        assert_vec2(n.content_position() - n.position, 7.0, 4.0);
        assert_vec2(n.content_size(), 90.0, 41.0);
        world.insert_resource(crate::UiScale::fixed(2.0));
        schedule.run(&mut world, 0.016);
        assert_eq!(
            node_of(&world, e).inset,
            gizmo_math::Vec4::new(14.0, 8.0, 6.0, 10.0),
            "scaled with the box"
        );
    }

    fn assert_vec2(got: Vec2, x: f32, y: f32) {
        assert!(
            (got.x - x).abs() < 1e-3 && (got.y - y).abs() < 1e-3,
            "expected ({x}, {y}), got ({}, {})",
            got.x,
            got.y
        );
    }

    /// `Display::Grid`: tracks in pixels and shares, a gap, implicit rows of a fixed height, an
    /// item spanning two columns and one placed on a line. A 330 px container, columns
    /// `100px 1fr 2fr` and a 10 px gap leave 210 px for three shares: 70 and 140.
    /// **A closed panel's children are hidden** — not drawn, not hit — and shown again when it
    /// opens. The label inside `dunya`'s closed inventory drew at the window's top-left corner,
    /// where its never-laid-out box sat, and a button there could have been hit.
    #[test]
    fn a_hidden_panel_hides_its_children() {
        use crate::components::Display;
        let (mut world, mut schedule) = make_world();
        set_window(&mut world, 800.0, 600.0);
        let panel = world.spawn();
        world.add_component(
            panel,
            Style {
                display: Display::None,
                ..column_style(300.0, 200.0)
            },
        );
        world.add_component(panel, Node::default());
        let label = world.spawn();
        world.add_component(label, sized_style(100.0, 40.0));
        world.add_component(label, Node::default());
        world.add_component(label, Parent(panel));
        world.add_component(panel, Children(vec![label]));
        schedule.run(&mut world, 0.016);
        assert!(
            !node_of(&world, panel).visible && !node_of(&world, label).visible,
            "a closed panel shows nothing"
        );
        world
            .get_resource_mut::<Input>()
            .unwrap()
            .set_mouse_position(5.0, 5.0);
        assert!(
            !crate::interaction::pointer_over_ui(&world),
            "the window's corner is not over a hidden box"
        );
        world
            .query_mut::<&mut Style>()
            .get_mut(panel)
            .unwrap()
            .display = Display::Flex;
        schedule.run(&mut world, 0.016);
        assert!(
            node_of(&world, panel).visible && node_of(&world, label).visible,
            "opened, it shows again"
        );
        assert!(crate::interaction::pointer_over_ui(&world));
    }

    #[test]
    fn a_grid_places_its_children_in_tracks() {
        use crate::components::{Display, GridPlacement, GridTrack, GridTracks};
        let (mut world, mut schedule) = make_world();
        set_window(&mut world, 800.0, 600.0);
        let grid = world.spawn();
        world.add_component(
            grid,
            Style {
                display: Display::Grid,
                width: Val::Px(330.0),
                height: Val::Px(300.0),
                grid_template_columns: GridTracks::new(&[
                    GridTrack::Px(100.0),
                    GridTrack::Fr(1.0),
                    GridTrack::Fr(2.0),
                ]),
                grid_auto_rows: GridTrack::Px(40.0),
                column_gap: Val::Px(10.0),
                row_gap: Val::Px(5.0),
                ..Default::default()
            },
        );
        world.add_component(grid, Node::default());
        let mut kids = Vec::new();
        // Cells 0..=3 auto-placed; 4 spans two columns; 5 sits on column line 3 of the next row.
        for i in 0..6 {
            let e = world.spawn();
            let mut style = Style::default();
            if i == 4 {
                style.grid_column = GridPlacement::Span(2);
            }
            if i == 5 {
                style.grid_column = GridPlacement::Line(3);
                style.grid_row = GridPlacement::Line(4);
            }
            world.add_component(e, style);
            world.add_component(e, Node::default());
            world.add_component(e, Parent(grid));
            kids.push(e);
        }
        world.add_component(grid, Children(kids.to_vec()));
        schedule.run(&mut world, 0.016);

        let share = (330.0 - 100.0 - 20.0) / 3.0;
        let col_x = [0.0, 110.0, 120.0 + share];
        let col_w = [100.0, share, 2.0 * share];
        let row_y = |r: usize| r as f32 * 45.0;
        // Row 1: 0 1 2; row 2: 3, then 4 spans columns 2–3.
        for (i, (c, r)) in [(0, 0), (1, 0), (2, 0), (0, 1)].into_iter().enumerate() {
            let n = node_of(&world, kids[i]);
            assert_vec2(n.position, col_x[c], row_y(r));
            assert_vec2(n.size, col_w[c], 40.0);
        }
        let span = node_of(&world, kids[4]);
        assert_vec2(span.position, col_x[1], row_y(1));
        assert_vec2(span.size, col_w[1] + 10.0 + col_w[2], 40.0);
        let placed = node_of(&world, kids[5]);
        assert_vec2(placed.position, col_x[2], row_y(3));
    }

    /// Explicit rows (pixels and a percentage of the container) and an item placed on a line and
    /// spanning from it: 200 px tall, rows `30px 50%` → 30 and 100; columns `25% 25% 50%` of 400.
    #[test]
    fn grid_rows_percentages_and_a_line_with_a_span() {
        use crate::components::{Display, GridPlacement, GridTrack, GridTracks};
        let (mut world, mut schedule) = make_world();
        set_window(&mut world, 800.0, 600.0);
        let grid = world.spawn();
        world.add_component(
            grid,
            Style {
                display: Display::Grid,
                width: Val::Px(400.0),
                height: Val::Px(200.0),
                grid_template_columns: GridTracks::new(&[
                    GridTrack::Percent(25.0),
                    GridTrack::Percent(25.0),
                    GridTrack::Percent(50.0),
                ]),
                grid_template_rows: GridTracks::new(&[
                    GridTrack::Px(30.0),
                    GridTrack::Percent(50.0),
                ]),
                ..Default::default()
            },
        );
        world.add_component(grid, Node::default());
        let item = world.spawn();
        world.add_component(
            item,
            Style {
                grid_column: GridPlacement::LineSpan(2, 2),
                grid_row: GridPlacement::Line(2),
                ..Default::default()
            },
        );
        world.add_component(item, Node::default());
        world.add_component(item, Parent(grid));
        world.add_component(grid, Children(vec![item]));
        schedule.run(&mut world, 0.016);
        let n = node_of(&world, item);
        assert_vec2(n.position, 100.0, 30.0);
        assert_vec2(n.size, 300.0, 100.0);
    }

    #[test]
    fn root_is_sized_and_placed_at_window_origin() {
        let (mut world, mut schedule) = make_world();
        let e = world.spawn();
        world.add_component(e, sized_style(120.0, 80.0));
        world.add_component(e, Node::default());

        schedule.run(&mut world, 0.016);

        let n = node_of(&world, e);
        assert_vec2(n.size, 120.0, 80.0);
        // A root (no Parent) is laid out at the top-left of the available space.
        assert_vec2(n.position, 0.0, 0.0);
    }

    /// An absolutely-positioned root is placed by its inset — `left`/`top` in pixels or percent,
    /// or `right`/`bottom` from the far edge — and a static root still sits at the origin.
    #[test]
    fn an_absolute_root_is_placed_by_its_inset() {
        use crate::components::{PositionType, UiRect};
        let (mut world, mut schedule) = make_world();
        set_window(&mut world, 800.0, 600.0);
        let spawn = |world: &mut World, inset: UiRect, position_type: PositionType| {
            let e = world.spawn();
            world.add_component(
                e,
                Style {
                    position_type,
                    inset,
                    width: Val::Px(100.0),
                    height: Val::Px(50.0),
                    ..Default::default()
                },
            );
            world.add_component(e, Node::default());
            e
        };
        let near = spawn(
            &mut world,
            UiRect {
                left: Val::Px(300.0),
                top: Val::Percent(10.0),
                right: Val::Auto,
                bottom: Val::Auto,
            },
            PositionType::Absolute,
        );
        let far = spawn(
            &mut world,
            UiRect {
                left: Val::Auto,
                top: Val::Auto,
                right: Val::Px(20.0),
                bottom: Val::Px(30.0),
            },
            PositionType::Absolute,
        );
        let flow = spawn(
            &mut world,
            UiRect {
                left: Val::Px(300.0),
                top: Val::Px(300.0),
                right: Val::Auto,
                bottom: Val::Auto,
            },
            PositionType::Relative,
        );
        schedule.run(&mut world, 0.016);
        assert_vec2(node_of(&world, near).position, 300.0, 60.0);
        assert_vec2(
            node_of(&world, far).position,
            800.0 - 20.0 - 100.0,
            600.0 - 30.0 - 50.0,
        );
        assert_vec2(node_of(&world, flow).position, 0.0, 0.0);
    }

    /// An absolute root's margins: beside the inset it is placed by, shared between two `Auto` ones, and
    /// taken from a root that spans the window. They were ignored: a corner panel could not stand off a
    /// percentage (`dugum`'s minimap, half way down a split screen).
    #[test]
    fn an_absolute_root_keeps_its_margins() {
        use crate::components::{PositionType, UiRect};
        let (mut world, mut schedule) = make_world();
        set_window(&mut world, 800.0, 600.0);
        let (px, no) = (Val::Px, Val::Auto);
        let mut spawn = |inset: UiRect, margin: UiRect, width: Val| {
            let e = world.spawn();
            let style = Style {
                position_type: PositionType::Absolute,
                inset,
                margin,
                width,
                height: px(50.0),
                ..Default::default()
            };
            world.add_component(e, style);
            world.add_component(e, Node::default());
            e
        };
        let zero = Val::ZERO;
        let low = UiRect::new(px(10.0), no, no, Val::Percent(50.0));
        let low = spawn(low, UiRect::new(px(5.0), zero, zero, px(18.0)), px(100.0));
        let middle = spawn(UiRect::ZERO, UiRect::AUTO, px(100.0));
        let right = UiRect::new(no, px(20.0), zero, zero);
        let right = spawn(UiRect::ZERO, right, px(100.0));
        let wide = UiRect::new(px(30.0), px(20.0), px(7.0), zero);
        let wide = spawn(UiRect::ZERO, wide, Val::Auto);
        let floating = UiRect::new(px(4.0), zero, px(6.0), zero);
        let floating = spawn(UiRect::AUTO, floating, px(100.0));
        schedule.run(&mut world, 0.016);
        assert_vec2(node_of(&world, low).position, 15.0, 300.0 - 18.0 - 50.0);
        assert_vec2(node_of(&world, middle).position, 350.0, 275.0);
        assert_vec2(node_of(&world, right).position, 680.0, 0.0);
        assert_vec2(node_of(&world, wide).position, 30.0, 7.0);
        assert_vec2(node_of(&world, wide).size, 750.0, 50.0);
        assert_vec2(node_of(&world, floating).position, 4.0, 6.0);
    }

    #[test]
    fn window_size_drives_percentage_root_layout() {
        let (mut world, mut schedule) = make_world();
        // The layout system copies WindowInfo into the available space each
        // frame; a percentage-sized root must resolve against the real size.
        set_window(&mut world, 800.0, 600.0);
        let e = world.spawn();
        world.add_component(
            e,
            Style {
                width: Val::Percent(100.0),
                height: Val::Percent(50.0),
                ..Default::default()
            },
        );
        world.add_component(e, Node::default());

        schedule.run(&mut world, 0.016);

        let n = node_of(&world, e);
        // `Val::Percent` is the CSS 0..=100 scale: 100% of 800 and 50% of 600.
        // A conversion that forwarded the number straight to taffy (which wants
        // a 0..=1 fraction) would give a 100x-too-large box here.
        assert_vec2(n.size, 800.0, 300.0);
    }

    /// An absolute root at the window's bottom-left, 100 × 50, and one spanning it: `(corner, span)`.
    fn corner_and_span(world: &mut World, safe: bool) -> (Entity, Entity) {
        let abs = |inset| Style {
            position_type: crate::components::PositionType::Absolute,
            inset,
            ..Default::default()
        };
        let corner = world.spawn();
        world.add_component(
            corner,
            Style {
                width: Val::Px(100.0),
                height: Val::Px(50.0),
                ..abs(UiRect {
                    left: Val::Px(10.0),
                    bottom: Val::Px(20.0),
                    right: Val::Auto,
                    top: Val::Auto,
                })
            },
        );
        let span = world.spawn();
        world.add_component(
            span,
            abs(UiRect {
                left: Val::Px(0.0),
                right: Val::Px(0.0),
                top: Val::Px(0.0),
                bottom: Val::Px(0.0),
            }),
        );
        for e in [corner, span] {
            world.add_component(e, Node::default());
            if safe {
                world.add_component(e, crate::components::SafeAreaRoot);
            }
        }
        (corner, span)
    }

    #[test]
    fn a_safe_area_root_is_laid_out_in_the_safe_area() {
        let (mut world, mut schedule) = make_world();
        set_window(&mut world, 800.0, 600.0);
        // A camera hole down the left edge, a navigation bar along the bottom.
        world.insert_resource(gizmo_core::window::SafeArea {
            left: 90.0,
            top: 0.0,
            right: 0.0,
            bottom: 40.0,
        });
        let (corner, span) = corner_and_span(&mut world, true);
        let (plain, _) = corner_and_span(&mut world, false);
        schedule.run(&mut world, 0.016);
        assert_vec2(
            node_of(&world, corner).position,
            90.0 + 10.0,
            600.0 - 40.0 - 20.0 - 50.0,
        );
        assert_vec2(node_of(&world, span).position, 90.0, 0.0);
        assert_vec2(node_of(&world, span).size, 800.0 - 90.0, 600.0 - 40.0);
        // Unmarked, the window's.
        assert_vec2(node_of(&world, plain).position, 10.0, 600.0 - 20.0 - 50.0);
    }

    #[test]
    fn a_safe_area_is_in_frame_pixels_and_the_layout_scaled() {
        let (mut world, mut schedule) = make_world();
        set_window(&mut world, 800.0, 600.0);
        world.insert_resource(crate::scale::UiScale::fixed(2.0));
        world.insert_resource(gizmo_core::window::SafeArea {
            left: 90.0,
            top: 0.0,
            right: 0.0,
            bottom: 0.0,
        });
        let (corner, _) = corner_and_span(&mut world, true);
        schedule.run(&mut world, 0.016);
        // 45 layout pixels of safe area, 10 of inset: 110 frame pixels in.
        assert_vec2(
            node_of(&world, corner).position,
            90.0 + 20.0,
            600.0 - 40.0 - 100.0,
        );
    }

    #[test]
    fn a_safe_area_root_without_a_safe_area_is_laid_out_in_the_window() {
        let (mut world, mut schedule) = make_world();
        set_window(&mut world, 800.0, 600.0);
        let (corner, span) = corner_and_span(&mut world, true);
        schedule.run(&mut world, 0.016);
        assert_vec2(node_of(&world, corner).position, 10.0, 600.0 - 20.0 - 50.0);
        assert_vec2(node_of(&world, span).size, 800.0, 600.0);
    }

    #[test]
    fn a_safe_area_wider_than_the_window_leaves_no_room() {
        let window = gizmo_math::Vec2::new(800.0, 600.0);
        let room = super::Room::safe(
            window,
            &gizmo_core::window::SafeArea {
                left: 500.0,
                top: 0.0,
                right: 500.0,
                bottom: 0.0,
            },
            1.0,
        );
        assert_eq!(room.size.x, 0.0);
        assert!(room.origin.x <= window.x);
    }

    #[test]
    fn an_absolute_root_with_both_insets_spans_the_window_between_them() {
        let (mut world, mut schedule) = make_world();
        set_window(&mut world, 800.0, 600.0);
        let e = world.spawn();
        world.add_component(
            e,
            Style {
                position_type: crate::components::PositionType::Absolute,
                inset: UiRect {
                    left: Val::Px(400.0),
                    right: Val::Px(0.0),
                    top: Val::Percent(10.0),
                    bottom: Val::Px(0.0),
                },
                ..Default::default()
            },
        );
        world.add_component(e, Node::default());
        schedule.run(&mut world, 0.016);
        let n = node_of(&world, e);
        // Right half, below the top tenth: 400 wide, 540 tall, at (400, 60).
        assert_vec2(n.size, 400.0, 540.0);
        assert_vec2(n.position, 400.0, 60.0);
    }

    #[test]
    fn px_percent_and_auto_widths_are_three_different_layouts() {
        // Pins the length distinction end-to-end, through the real system: the
        // same numeric value means three different things depending on the
        // `Val` variant. `auto` on a childless leaf collapses to zero width.
        let (mut world, mut schedule) = make_world();
        set_window(&mut world, 1000.0, 500.0);

        let spawn = |world: &mut World, width: Val| {
            let e = world.spawn();
            world.add_component(
                e,
                Style {
                    width,
                    height: Val::Px(10.0),
                    ..Default::default()
                },
            );
            world.add_component(e, Node::default());
            e
        };
        let px = spawn(&mut world, Val::Px(40.0));
        let percent = spawn(&mut world, Val::Percent(40.0));
        let auto = spawn(&mut world, Val::Auto);

        schedule.run(&mut world, 0.016);

        assert_vec2(node_of(&world, px).size, 40.0, 10.0);
        assert_vec2(node_of(&world, percent).size, 400.0, 10.0);
        assert_vec2(node_of(&world, auto).size, 0.0, 10.0);
    }

    #[test]
    fn child_positions_accumulate_ancestor_offsets_into_absolute_coords() {
        // Three-level tree: root -> mid -> leaf. Padding on root and mid pushes
        // each descendant to a non-zero PARENT-RELATIVE offset. The layout tree
        // stores parent-relative locations; the write-back must accumulate them
        // into ABSOLUTE window coordinates (the contract the hit-test relies on).
        let (mut world, mut schedule) = make_world();

        let root = world.spawn();
        world.add_component(root, padded_style(400.0, 400.0, 100.0, 70.0));
        world.add_component(root, Node::default());

        let mid = world.spawn();
        world.add_component(mid, padded_style(200.0, 200.0, 20.0, 30.0));
        world.add_component(mid, Node::default());
        world.add_component(mid, Parent(root));

        let leaf = world.spawn();
        world.add_component(leaf, sized_style(50.0, 50.0));
        world.add_component(leaf, Node::default());
        world.add_component(leaf, Parent(mid));

        world.add_component(root, Children(vec![mid]));
        world.add_component(mid, Children(vec![leaf]));

        schedule.run(&mut world, 0.016);

        // Read the engine's own parent-relative locations from the shared context
        // and independently reconstruct the expected absolute positions. This
        // keeps the assertion agnostic to the exact flexbox math while still
        // pinning down the accumulation logic under test.
        let (loc_root, loc_mid, loc_leaf) = {
            let ctx = world.get_resource::<UiContext>().unwrap();
            let rel = |e: Entity| ctx.relative_layout(e).unwrap().1;
            (rel(root), rel(mid), rel(leaf))
        };

        let pr = node_of(&world, root).position;
        let pm = node_of(&world, mid).position;
        let pl = node_of(&world, leaf).position;

        // Root: relative == absolute (it has no ancestors).
        assert_vec2(pr, loc_root.x, loc_root.y);
        // Child absolute = parent absolute + child relative.
        let expect_mid = loc_root + loc_mid;
        assert_vec2(pm, expect_mid.x, expect_mid.y);
        // Grandchild accumulates the whole ancestor chain.
        let expect_leaf = loc_root + loc_mid + loc_leaf;
        assert_vec2(pl, expect_leaf.x, expect_leaf.y);

        // Regression guard for the exact bug the write-back comment warns about:
        // padding gave `mid` a non-zero relative offset, so the grandchild's
        // absolute position must be strictly greater than its parent-relative
        // location alone — proving the ancestor offset was added in, not dropped.
        assert!(
            loc_mid.x > 0.0 && loc_mid.y > 0.0,
            "padding should offset mid within root"
        );
        assert!(
            pl.x > loc_leaf.x + 1.0 && pl.y > loc_leaf.y + 1.0,
            "grandchild absolute {pl:?} must exceed its parent-relative {loc_leaf:?}"
        );
    }

    /// A [`Scroll`](crate::components::Scroll) node moves its children up by its offset, clamped
    /// to how far they reach past its box — and its own box stays put.
    #[test]
    fn a_classic_scrollbar_takes_its_room_only_while_the_content_overflows() {
        use crate::components::{Scroll, Scrollbar};
        let (mut world, mut schedule) = make_world();
        let list = world.spawn();
        // 200 × 100 with a 2 px border, rows stretched across it: Chrome's `overflow: auto` list.
        let mut style = column_style(200.0, 100.0);
        style.border = UiRect::all(Val::Px(2.0));
        world.add_component(list, style);
        world.add_component(list, Node::default());
        world.add_component(
            list,
            Scroll::default().with_bar(Scrollbar::new(8.0, gizmo_math::Vec4::ONE, 4.0)),
        );
        let row = |world: &mut World| {
            let r = world.spawn();
            world.add_component(
                r,
                Style {
                    height: Val::Px(40.0),
                    ..Default::default()
                },
            );
            world.add_component(r, Node::default());
            world.add_component(r, Parent(list));
            r
        };
        let rows: Vec<Entity> = (0..2).map(|_| row(&mut world)).collect();
        world.add_component(list, Children(rows.clone()));

        // Two rows fit: no bar, the rows as wide as the inside (196), no thumb.
        schedule.run(&mut world, 0.016);
        let sc = *world.query::<&Scroll>().get(list).unwrap();
        assert!(!sc.bar_shown());
        assert_eq!(node_of(&world, rows[0]).size.x, 196.0);
        assert!(sc.thumb(&node_of(&world, list)).is_none());

        // Five overflow (200 in 96): the bar shows in the SAME frame, the rows 8 narrower beside it, and its
        // thumb fills the strip inside the right border, along the padding box (96 × 96 / 200 long).
        let more: Vec<Entity> = (0..3).map(|_| row(&mut world)).collect();
        let all: Vec<Entity> = rows.iter().chain(&more).copied().collect();
        world.add_component(list, Children(all.clone()));
        schedule.run(&mut world, 0.016);
        let sc = *world.query::<&Scroll>().get(list).unwrap();
        assert!(sc.bar_shown());
        assert_eq!(node_of(&world, all[0]).size.x, 188.0);
        assert_vec2(sc.max_offset(), 0.0, 104.0);
        let (at, size) = sc.thumb(&node_of(&world, list)).expect("it overflows");
        assert_vec2(at, 190.0, 2.0);
        assert_vec2(size, 8.0, 96.0 * 96.0 / 200.0);
        // Dragging it to the bottom of its track scrolls to the end.
        let mut s2 = sc;
        let node = node_of(&world, list);
        s2.drag_thumb(&node, true, true, Vec2::new(194.0, 2.0 + size.y * 0.5));
        s2.drag_thumb(&node, false, true, Vec2::new(194.0, 500.0));
        assert_eq!(s2.offset.y, 104.0);
        // The strip is the bar's: a press beside it, on the content, is not.
        assert!(!s2.in_bar_strip(&node, Vec2::new(188.0, 50.0)));
        assert!(s2.in_bar_strip(&node, Vec2::new(191.0, 50.0)));

        // Back to two: the bar goes, the rows take the width back.
        world.add_component(list, Children(rows.clone()));
        for &e in &more {
            world.despawn(e);
        }
        schedule.run(&mut world, 0.016);
        assert!(!world.query::<&Scroll>().get(list).unwrap().bar_shown());
        assert_eq!(node_of(&world, rows[0]).size.x, 196.0);
    }

    /// A box whose children all go in one frame — among them an absolutely positioned one — is laid out
    /// again, now with no children. (taffy 0.16 lays a childless node out as a leaf, which leaves the list of
    /// absolute descendants it positioned last time in place, and its rounding pass then walked into the
    /// removed nodes: "invalid SlotMap key used". Aevum's main menu hit it going to its Profil page.)
    #[test]
    fn a_box_that_loses_all_its_children_lays_out_again() {
        use crate::components::PositionType;
        let (mut world, mut schedule) = make_world();
        let root = world.spawn();
        world.add_component(root, column_style(200.0, 200.0));
        world.add_component(root, Node::default());
        let mut abs = sized_style(20.0, 20.0);
        abs.position_type = PositionType::Absolute;
        abs.inset = UiRect {
            left: Val::Px(5.0),
            top: Val::Px(7.0),
            ..UiRect::ZERO
        };
        let kids: Vec<Entity> = [sized_style(50.0, 30.0), abs]
            .into_iter()
            .map(|st| {
                let k = world.spawn();
                world.add_component(k, st);
                world.add_component(k, Node::default());
                world.add_component(k, Parent(root));
                k
            })
            .collect();
        world.add_component(root, Children(kids.clone()));
        schedule.run(&mut world, 0.016);
        assert_vec2(node_of(&world, kids[1]).position, 5.0, 7.0);

        for &k in &kids {
            world.despawn(k);
        }
        world.add_component(root, Children(Vec::new()));
        schedule.run(&mut world, 0.016);
        schedule.run(&mut world, 0.016);
        assert_vec2(node_of(&world, root).size, 200.0, 200.0);
    }

    /// The same, in the frame its parent is hidden: an absolutely placed screen-filling box under an
    /// absolutely placed root loses its absolutely placed children as the root goes `Display::None`.
    #[test]
    fn a_box_that_loses_its_children_as_its_parent_hides_lays_out_again() {
        use crate::components::{Display, PositionType};
        let (mut world, mut schedule) = make_world();
        let whole = UiRect {
            left: Val::Px(0.0),
            right: Val::Px(0.0),
            top: Val::Px(0.0),
            bottom: Val::Px(0.0),
        };
        let abs = |inset: UiRect| Style {
            position_type: PositionType::Absolute,
            inset,
            ..Default::default()
        };
        let root = world.spawn();
        world.add_component(root, abs(whole));
        world.add_component(root, Node::default());
        let shade = world.spawn();
        world.add_component(shade, abs(whole));
        world.add_component(shade, Node::default());
        world.add_component(shade, Parent(root));
        world.add_component(root, Children(vec![shade]));
        let strips: Vec<Entity> = (0..3)
            .map(|i| {
                let k = world.spawn();
                let mut st = abs(UiRect {
                    left: Val::Px(0.0),
                    right: Val::Px(0.0),
                    top: Val::Px(i as f32 * 10.0),
                    bottom: Val::Auto,
                });
                st.height = Val::Px(30.0);
                world.add_component(k, st);
                world.add_component(k, Node::default());
                world.add_component(k, Parent(shade));
                k
            })
            .collect();
        world.add_component(shade, Children(strips.clone()));
        schedule.run(&mut world, 0.016);
        for &k in &strips {
            world.despawn(k);
        }
        world.add_component(shade, Children(Vec::new()));
        world.add_component(
            root,
            Style {
                display: Display::None,
                ..abs(whole)
            },
        );
        schedule.run(&mut world, 0.016);
        schedule.run(&mut world, 0.016);
        world.add_component(root, abs(whole));
        schedule.run(&mut world, 0.016);
        assert_vec2(node_of(&world, shade).size, 1280.0, 720.0);
    }

    /// The same for a hidden box in the flow, not a root: its absolutely placed child goes while it
    /// is hidden, and comes back laid out when it shows again.
    #[test]
    fn a_hidden_box_whose_absolute_child_goes_lays_out_again() {
        use crate::components::{Display, PositionType};
        let (mut world, mut schedule) = make_world();
        let root = world.spawn();
        world.add_component(root, column_style(400.0, 300.0));
        world.add_component(root, Node::default());
        let panel = world.spawn();
        world.add_component(panel, sized_style(200.0, 100.0));
        world.add_component(panel, Node::default());
        world.add_component(panel, Parent(root));
        world.add_component(root, Children(vec![panel]));
        let mut abs = sized_style(20.0, 20.0);
        abs.position_type = PositionType::Absolute;
        abs.inset = UiRect {
            left: Val::Px(5.0),
            top: Val::Px(7.0),
            ..UiRect::ZERO
        };
        let (tip, keep) = (world.spawn(), world.spawn());
        for k in [tip, keep] {
            world.add_component(k, abs);
            world.add_component(k, Node::default());
            world.add_component(k, Parent(panel));
        }
        world.add_component(panel, Children(vec![tip, keep]));
        schedule.run(&mut world, 0.016);
        world.add_component(
            panel,
            Style {
                display: Display::None,
                ..sized_style(200.0, 100.0)
            },
        );
        schedule.run(&mut world, 0.016);
        world.despawn(tip);
        world.add_component(panel, Children(vec![keep]));
        schedule.run(&mut world, 0.016);
        world.add_component(panel, sized_style(200.0, 100.0));
        schedule.run(&mut world, 0.016);
        assert_vec2(node_of(&world, keep).position, 5.0, 7.0);
        assert_vec2(node_of(&world, keep).size, 20.0, 20.0);
    }

    #[test]
    fn a_scrolled_lists_end_keeps_its_last_rows_bottom_margin() {
        use crate::components::Scroll;
        let (mut world, mut schedule) = make_world();
        let list = world.spawn();
        world.add_component(list, column_style(100.0, 100.0));
        world.add_component(list, Node::default());
        world.add_component(list, Scroll::default());
        let rows: Vec<Entity> = (0..5)
            .map(|i| {
                let r = world.spawn();
                let mut st = sized_style(100.0, 40.0);
                if i == 4 {
                    st.margin.bottom = Val::Px(9.0);
                }
                world.add_component(r, st);
                world.add_component(r, Node::default());
                world.add_component(r, Parent(list));
                r
            })
            .collect();
        world.add_component(list, Children(rows.to_vec()));
        schedule.run(&mut world, 0.016);
        // Five 40 px rows and the last one's 9 px margin in a 100 px box: Chrome scrolls 109, not 100.
        assert_vec2(
            world.query::<&Scroll>().get(list).unwrap().max_offset(),
            0.0,
            109.0,
        );
    }

    #[test]
    fn a_scroll_node_moves_its_children_by_its_clamped_offset() {
        use crate::components::Scroll;
        let (mut world, mut schedule) = make_world();
        let list = world.spawn();
        world.add_component(list, column_style(100.0, 100.0));
        world.add_component(list, Node::default());
        world.add_component(list, Scroll::default());
        let rows: Vec<Entity> = (0..5)
            .map(|_| {
                let r = world.spawn();
                world.add_component(r, sized_style(100.0, 40.0));
                world.add_component(r, Node::default());
                world.add_component(r, Parent(list));
                r
            })
            .collect();
        world.add_component(list, Children(rows.to_vec()));

        schedule.run(&mut world, 0.016);
        // Five 40 px rows in a 100 px box: they reach 200, so it can scroll 100.
        let max = world.query::<&Scroll>().get(list).unwrap().max_offset();
        assert_vec2(max, 0.0, 100.0);
        assert_vec2(node_of(&world, rows[1]).position, 0.0, 40.0);

        world
            .query_mut::<&mut Scroll>()
            .get_mut(list)
            .unwrap()
            .offset
            .y = 30.0;
        schedule.run(&mut world, 0.016);
        assert_vec2(node_of(&world, rows[1]).position, 0.0, 10.0);
        assert_vec2(node_of(&world, rows[0]).position, 0.0, -30.0);
        assert_vec2(node_of(&world, list).position, 0.0, 0.0);

        // Past the end is clamped: the last row's bottom meets the box's bottom.
        world
            .query_mut::<&mut Scroll>()
            .get_mut(list)
            .unwrap()
            .offset
            .y = 500.0;
        schedule.run(&mut world, 0.016);
        assert_eq!(world.query::<&Scroll>().get(list).unwrap().offset.y, 100.0);
        assert_vec2(node_of(&world, rows[4]).position, 0.0, 60.0);

        // With padding, the end keeps the bottom padding below the last row, as the start keeps
        // the top padding above the first: 10 + 200 + 10 in a 100 px box scrolls 120. (And the
        // 100 px rows now overflow the 80 px inside sideways, by 20.)
        world
            .query_mut::<&mut Style>()
            .get_mut(list)
            .unwrap()
            .padding = UiRect::all(Val::Px(10.0));
        world
            .query_mut::<&mut Scroll>()
            .get_mut(list)
            .unwrap()
            .offset
            .y = 500.0;
        schedule.run(&mut world, 0.016);
        assert_vec2(
            world.query::<&Scroll>().get(list).unwrap().max_offset(),
            20.0,
            120.0,
        );
        assert_vec2(node_of(&world, rows[4]).position, 10.0, 50.0);
    }

    /// A node sized by its content: a `ContentMeasure` answers for it, the answer becomes its
    /// `ContentSize` before layout in the same frame, an `Auto` side takes it (padding on top), a
    /// set side keeps its own length (the other stretched to the row), a row of such nodes is as wide
    /// as they are; when the measure
    /// stops answering, the size goes.
    #[test]
    fn a_node_with_auto_sides_takes_the_size_its_content_measures() {
        use crate::components::{ContentMeasure, ContentSize, UiRect};
        let (mut world, mut schedule) = make_world();
        set_window(&mut world, 800.0, 600.0);
        let row = world.spawn();
        world.add_component(
            row,
            Style {
                column_gap: Val::Px(6.0),
                ..Default::default()
            },
        );
        world.add_component(row, Node::default());
        let icon = world.spawn();
        world.add_component(icon, sized_style(20.0, 20.0));
        world.add_component(icon, Node::default());
        let label = world.spawn();
        world.add_component(
            label,
            Style {
                padding: UiRect::all(Val::Px(4.0)),
                ..Default::default()
            },
        );
        world.add_component(label, Node::default());
        let fixed = world.spawn();
        world.add_component(
            fixed,
            Style {
                width: Val::Px(50.0),
                ..Default::default()
            },
        );
        world.add_component(fixed, Node::default());
        for c in [icon, label, fixed] {
            world.add_component(c, Parent(row));
        }
        world.add_component(row, Children(vec![icon, label, fixed]));
        let wide = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(70));
        let w = wide.clone();
        world.insert_resource(ContentMeasure(std::sync::Arc::new(
            move |_world: &World, e: Entity| {
                let x = w.load(std::sync::atomic::Ordering::Relaxed) as f32;
                (e == label || e == fixed)
                    .then_some(gizmo_math::Vec2::new(x, 18.0))
                    .filter(|_| x > 0.0)
            },
        )));
        schedule.run(&mut world, 0.016);
        assert_vec2(node_of(&world, label).size, 78.0, 26.0);
        // (stretched to the row, as CSS's `align-items: normal` does)
        assert_vec2(node_of(&world, fixed).size, 50.0, 26.0);
        assert_vec2(node_of(&world, label).position, 26.0, 0.0);
        assert_vec2(
            node_of(&world, row).size,
            20.0 + 6.0 + 78.0 + 6.0 + 50.0,
            26.0,
        );
        // The label grows in this frame's layout, not the next one's.
        wide.store(120, std::sync::atomic::Ordering::Relaxed);
        schedule.run(&mut world, 0.016);
        assert_vec2(node_of(&world, label).size, 128.0, 26.0);
        // No answer: the size it gave goes with it.
        wide.store(0, std::sync::atomic::Ordering::Relaxed);
        schedule.run(&mut world, 0.016);
        assert!(world.query::<&ContentSize>().get(label).is_none());
        assert_vec2(node_of(&world, label).size, 8.0, 20.0);
    }

    /// A `UiScale` multiplies every layout pixel — sizes, padding, position — and a `fit` scale
    /// follows the window; a percentage is still of the window. A scroll offset stays in window
    /// pixels, its extent scaled with the content.
    #[test]
    fn a_ui_scale_multiplies_the_layout_into_window_pixels() {
        use crate::components::Scroll;
        use crate::scale::UiScale;
        let (mut world, mut schedule) = make_world();
        set_window(&mut world, 1000.0, 1000.0);
        world.insert_resource(UiScale::fixed(2.0));
        let root = world.spawn();
        world.add_component(root, padded_style(100.0, 300.0, 10.0, 20.0));
        world.add_component(root, Node::default());
        let child = world.spawn();
        world.add_component(child, sized_style(30.0, 40.0));
        world.add_component(child, Node::default());
        world.add_component(child, Parent(root));
        world.add_component(root, Children(vec![child]));
        let wide = world.spawn();
        world.add_component(
            wide,
            Style {
                width: Val::Percent(100.0),
                height: Val::Px(5.0),
                ..Default::default()
            },
        );
        world.add_component(wide, Node::default());
        schedule.run(&mut world, 0.016);
        assert_vec2(node_of(&world, root).size, 200.0, 600.0);
        assert_vec2(node_of(&world, child).position, 20.0, 40.0);
        assert_vec2(node_of(&world, child).size, 60.0, 80.0);
        assert_vec2(node_of(&world, wide).size, 1000.0, 10.0);

        // Designed for 1280×720, shown in 640×720: half size, and the factor is readable.
        world.insert_resource(UiScale::fit(1280.0, 720.0));
        set_window(&mut world, 640.0, 720.0);
        schedule.run(&mut world, 0.016);
        assert_eq!(world.get_resource::<UiScale>().unwrap().factor(), 0.5);
        assert_vec2(node_of(&world, root).size, 50.0, 150.0);
        assert_vec2(node_of(&world, child).position, 5.0, 10.0);
        assert_vec2(node_of(&world, wide).size, 640.0, 2.5);

        // A list at ×2: five 40 px rows in a 100 px box reach 200, so it scrolls 100 layout
        // pixels = 200 window pixels; an offset of 50 window pixels moves the rows by 50.
        world.insert_resource(UiScale::fixed(2.0));
        let list = world.spawn();
        world.add_component(list, column_style(100.0, 100.0));
        world.add_component(list, Node::default());
        world.add_component(list, Scroll::default());
        let rows: Vec<Entity> = (0..5)
            .map(|_| {
                let r = world.spawn();
                world.add_component(r, sized_style(100.0, 40.0));
                world.add_component(r, Node::default());
                world.add_component(r, Parent(list));
                r
            })
            .collect();
        world.add_component(list, Children(rows.to_vec()));
        schedule.run(&mut world, 0.016);
        assert_vec2(
            world.query::<&Scroll>().get(list).unwrap().max_offset(),
            0.0,
            200.0,
        );
        world
            .query_mut::<&mut Scroll>()
            .get_mut(list)
            .unwrap()
            .offset
            .y = 50.0;
        schedule.run(&mut world, 0.016);
        assert_vec2(node_of(&world, rows[1]).position, 0.0, 30.0);
    }

    /// A `UiTransform` moves a box after layout — its children with it, its siblings not, scaled
    /// like every layout pixel — and a `UiTween` drives it, giving a bare element its transform.
    #[test]
    fn a_ui_transform_moves_the_box_and_its_children_and_a_tween_drives_it() {
        use crate::animate::{UiTransform, UiTween};
        let (mut world, mut schedule) = make_world();
        let root = world.spawn();
        world.add_component(root, column_style(300.0, 300.0));
        world.add_component(root, Node::default());
        let card = world.spawn();
        world.add_component(card, padded_style(100.0, 100.0, 10.0, 10.0));
        world.add_component(card, Node::default());
        world.add_component(card, Parent(root));
        let label = world.spawn();
        world.add_component(label, sized_style(20.0, 20.0));
        world.add_component(label, Node::default());
        world.add_component(label, Parent(card));
        world.add_component(card, Children(vec![label]));
        let next = world.spawn();
        world.add_component(next, sized_style(100.0, 50.0));
        world.add_component(next, Node::default());
        world.add_component(next, Parent(root));
        world.add_component(root, Children(vec![card, next]));

        world.add_component(
            card,
            UiTransform {
                translation: Vec2::new(40.0, 5.0),
                opacity: 1.0,
                ..Default::default()
            },
        );
        schedule.run(&mut world, 0.016);
        assert_vec2(node_of(&world, card).position, 40.0, 5.0);
        assert_vec2(node_of(&world, label).position, 50.0, 15.0);
        assert_vec2(node_of(&world, next).position, 0.0, 100.0);

        world.insert_resource(crate::UiScale::fixed(2.0));
        schedule.run(&mut world, 0.016);
        assert_vec2(node_of(&world, label).position, 100.0, 30.0);
        world.insert_resource(crate::UiScale::fixed(1.0));

        // A tween on an element with no transform: it is given one, then moves it.
        let mut time = gizmo_core::time::Time::default();
        time.update(0.25);
        world.insert_resource(time);
        world.add_component(next, UiTween::translation(Vec2::new(100.0, 0.0), 0.5));
        schedule.run(&mut world, 0.016);
        assert!(
            world.query::<&UiTransform>().get(next).is_some(),
            "no transform was added"
        );
        schedule.run(&mut world, 0.016);
        assert_vec2(node_of(&world, next).position, 50.0, 100.0);
        schedule.run(&mut world, 0.016);
        assert_vec2(node_of(&world, next).position, 100.0, 100.0);
        assert!(world.query::<&UiTween>().get(next).unwrap().is_finished());
    }

    /// **`UiTransform::scale` is CSS's `transform: scale`.** A 100 × 100 card with 10 px of padding, scaled
    /// by 2, grows about its centre to 200 × 200 at (-50, -50) — its padding and its child with it, the child
    /// 20 × 20 → 40 × 40 at 20 px in — while its sibling stays where the layout put it. A child's own scale is
    /// on top of its parent's, about its own centre; a tween drives it.
    #[test]
    fn a_ui_transform_scales_the_box_and_its_children_about_its_centre() {
        use crate::animate::{UiTransform, UiTween};
        let (mut world, mut schedule) = make_world();
        let root = world.spawn();
        world.add_component(root, column_style(300.0, 300.0));
        world.add_component(root, Node::default());
        let card = world.spawn();
        world.add_component(card, padded_style(100.0, 100.0, 10.0, 10.0));
        world.add_component(card, Node::default());
        world.add_component(card, Parent(root));
        let label = world.spawn();
        world.add_component(label, sized_style(20.0, 20.0));
        world.add_component(label, Node::default());
        world.add_component(label, Parent(card));
        world.add_component(card, Children(vec![label]));
        let next = world.spawn();
        world.add_component(next, sized_style(100.0, 50.0));
        world.add_component(next, Node::default());
        world.add_component(next, Parent(root));
        world.add_component(root, Children(vec![card, next]));

        world.add_component(
            card,
            UiTransform {
                scale: 2.0,
                ..Default::default()
            },
        );
        schedule.run(&mut world, 0.016);
        let n = node_of(&world, card);
        assert_vec2(n.position, -50.0, -50.0);
        assert_vec2(n.size, 200.0, 200.0);
        assert_eq!((n.scale, n.inset.x), (2.0, 20.0));
        assert_vec2(node_of(&world, label).position, -30.0, -30.0);
        assert_vec2(node_of(&world, label).size, 40.0, 40.0);
        assert_eq!(node_of(&world, label).scale, 2.0);
        assert_vec2(node_of(&world, next).position, 0.0, 100.0);
        assert_eq!(node_of(&world, next).scale, 1.0);

        // The label at half its own size, about its own centre (-10, -10 in the card's frame, -10 × 2 … ).
        world.add_component(
            label,
            UiTransform {
                scale: 0.5,
                ..Default::default()
            },
        );
        schedule.run(&mut world, 0.016);
        assert_vec2(node_of(&world, label).position, -20.0, -20.0);
        assert_vec2(node_of(&world, label).size, 20.0, 20.0);
        assert_eq!(node_of(&world, label).scale, 1.0);

        let mut time = gizmo_core::time::Time::default();
        time.update(0.25);
        world.insert_resource(time);
        world.add_component(card, UiTween::scale(1.0, 0.5));
        schedule.run(&mut world, 0.016);
        assert_vec2(node_of(&world, card).size, 150.0, 150.0);
        schedule.run(&mut world, 0.016);
        assert_vec2(node_of(&world, card).size, 100.0, 100.0);
        assert_vec2(node_of(&world, card).position, 0.0, 0.0);
    }

    /// **A grid row is as tall as what its items hold.** A label column — an icon's 30 px line over a 15 px
    /// name, 4 px apart — beside an `fr` column whose cell asks for at least 44: the row is 49, the label's.
    /// Taffy 0.13 sized it from the cell alone (and to 0 with the cell gone) whenever the grid had an `fr` or
    /// `auto` column: an item whose height comes from its children contributed nothing (Aevum's tech tree, its
    /// empty category rows 5 px short). Taffy 0.14 fixed it.
    #[test]
    fn a_grid_row_is_as_tall_as_an_items_content_beside_an_fr_column() {
        use crate::components::{Display, FlexDirection, GridTrack, GridTracks};
        let (mut world, mut schedule) = make_world();
        let grid = world.spawn();
        world.add_component(
            grid,
            Style {
                display: Display::Grid,
                width: Val::Px(300.0),
                grid_template_columns: GridTracks::new(&[GridTrack::Px(84.0), GridTrack::Fr(1.0)]),
                ..Default::default()
            },
        );
        world.add_component(grid, Node::default());
        let label = world.spawn();
        world.add_component(
            label,
            Style {
                flex_direction: FlexDirection::Column,
                row_gap: Val::Px(4.0),
                ..Default::default()
            },
        );
        world.add_component(label, Node::default());
        world.add_component(label, Parent(grid));
        let icon = world.spawn();
        world.add_component(
            icon,
            Style {
                height: Val::Px(30.0),
                flex_shrink: 0.0,
                ..Default::default()
            },
        );
        world.add_component(icon, Node::default());
        world.add_component(icon, Parent(label));
        let name = world.spawn();
        world.add_component(name, sized_style(20.0, 15.0));
        world.add_component(name, Node::default());
        world.add_component(name, Parent(label));
        world.add_component(label, Children(vec![icon, name]));
        let cell = world.spawn();
        world.add_component(
            cell,
            Style {
                min_height: Val::Px(44.0),
                ..Default::default()
            },
        );
        world.add_component(cell, Node::default());
        world.add_component(cell, Parent(grid));
        world.add_component(grid, Children(vec![label, cell]));
        schedule.run(&mut world, 0.016);
        assert_eq!(node_of(&world, label).size.y, 49.0, "the label's content");
        assert_eq!(node_of(&world, cell).size.y, 49.0, "the row is the label's");
        world.add_component(grid, Children(vec![label]));
        world.despawn(cell);
        schedule.run(&mut world, 0.016);
        assert_eq!(node_of(&world, label).size.y, 49.0, "alone in the grid too");
    }

    /// A `Children` cycle must not reach the layout engine.
    ///
    /// The recursion this guards is not ours. Step 3 mirrors the ECS edges into the layout
    /// tree and `compute_root_layout` walks them, so before the fix a loop hanging off a root
    /// recursed inside taffy until the stack was gone — and a stack overflow in Rust is an
    /// immediate ABORT, with no unwind and no `catch_unwind`. That is also why this test needs
    /// no deadline harness: the pre-fix failure kills the test binary, and cargo reports that.
    ///
    /// The cycle is written straight into `Children`, because that is how one arrives:
    /// `add_child` refuses to build one, but scene loading writes a file's parent edges
    /// verbatim, and a UI tree is as loadable as any other.
    #[test]
    fn a_children_cycle_under_a_root_does_not_reach_the_layout_engine() {
        let (mut world, mut schedule) = make_world();
        set_window(&mut world, 800.0, 600.0);

        let root = world.spawn();
        let a = world.spawn();
        let b = world.spawn();
        for e in [root, a, b] {
            world.add_component(e, sized_style(100.0, 50.0));
            world.add_component(e, Node::default());
        }
        // root -> a -> b -> root. Only `root` is parentless, so it is the only root and the
        // descent has to reach the loop through it.
        world.add_component(a, Parent(root));
        world.add_component(b, Parent(a));
        world.add_component(root, Children(vec![a]));
        world.add_component(a, Children(vec![b]));
        world.add_component(b, Children(vec![root]));

        schedule.run(&mut world, 0.016);

        // Terminating at all is the assertion. The sizes are the evidence that the tree was
        // still laid out rather than abandoned — and `b`, on the far side of the back-edge,
        // is the one a guard that stopped too early would leave at `Node::default()`.
        assert_vec2(node_of(&world, root).size, 100.0, 50.0);
        assert_vec2(node_of(&world, a).size, 100.0, 50.0);
        assert_vec2(node_of(&world, b).size, 100.0, 50.0);
    }

    /// `Node.position` must be built from the parent **taffy** gave the node, not from whichever
    /// ancestor a second walk happens to reach it through.
    ///
    /// Step 3 claims a shared child at PUSH time, so the shallowest reacher wins; the write-back
    /// used to read `Children` and dedup at POP time, which on this fixture resolves the same
    /// child to a different parent. `local` is measured by taffy against the parent it actually
    /// has, so adding it to the other ancestor's origin puts `Node.position` somewhere the box
    /// is not — and `Node.position` is what `ui_interaction_system` hit-tests, so the clickable
    /// rectangle stops matching the visible one.
    #[test]
    fn the_write_back_uses_the_parent_taffy_actually_gave_the_node() {
        let (mut world, mut schedule) = make_world();
        set_window(&mut world, 800.0, 600.0);

        let root = world.spawn();
        let a = world.spawn();
        let b = world.spawn();
        world.add_component(root, column_style(300.0, 300.0));
        for e in [a, b] {
            world.add_component(e, sized_style(100.0, 50.0));
        }
        for e in [root, a, b] {
            world.add_component(e, Node::default());
        }
        world.add_component(a, Parent(root));
        world.add_component(b, Parent(a));
        // `root` names BOTH of them and lists `b` first; `a` also names `b`. The mirror pops
        // `a` before `b` (LIFO), so the pre-fix write-back reached `b` through `a` and added
        // `b`'s root-relative offset to `a`'s origin.
        world.add_component(root, Children(vec![b, a]));
        world.add_component(a, Children(vec![b]));

        schedule.run(&mut world, 0.016);

        // Column: taffy stacks the root's two children, `b` first.
        assert_vec2(node_of(&world, b).position, 0.0, 0.0);
        assert_vec2(node_of(&world, a).position, 0.0, 50.0);
    }

    /// An entity with no `Style` has no layout node, so it can parent nothing — and must not be
    /// able to take a child away from a styled parent that can.
    ///
    /// `UiContext::set_children` returns early for an untracked parent, so the claim attaches
    /// nothing; before the guard it still consumed the child, leaving it parented to nothing,
    /// never laid out, and its `Node` written from taffy's zero default. An unstyled entity
    /// whose `Children` names a UI entity is something a scene file is free to say.
    #[test]
    fn an_unstyled_entity_cannot_take_a_child_out_of_the_layout_tree() {
        let (mut world, mut schedule) = make_world();
        set_window(&mut world, 800.0, 600.0);

        let root = world.spawn();
        let styled_parent = world.spawn();
        let unstyled = world.spawn();
        let child = world.spawn();

        world.add_component(root, column_style(400.0, 400.0));
        world.add_component(styled_parent, padded_style(200.0, 100.0, 10.0, 20.0));
        world.add_component(child, sized_style(50.0, 25.0));
        for e in [root, styled_parent, child] {
            world.add_component(e, Node::default());
        }
        // `unstyled` gets NO Style — it never enters `current_entities` and has no layout node.
        world.add_component(styled_parent, Parent(root));
        world.add_component(unstyled, Parent(root));
        world.add_component(child, Parent(styled_parent));

        // Both name `child`. `unstyled` is listed second, so the mirror pops it FIRST.
        world.add_component(root, Children(vec![styled_parent, unstyled]));
        world.add_component(styled_parent, Children(vec![child]));
        world.add_component(unstyled, Children(vec![child]));

        schedule.run(&mut world, 0.016);

        // A zero size is the pre-fix signature: taffy answers for a node it never computed, so
        // the orphaned child's `Node` is written from the default layout rather than left alone.
        assert_vec2(node_of(&world, child).size, 50.0, 25.0);
        assert_vec2(node_of(&world, child).position, 10.0, 20.0);
    }

    #[test]
    fn layout_node_is_created_then_reclaimed_when_style_removed() {
        let (mut world, mut schedule) = make_world();
        let e = world.spawn();
        world.add_component(e, sized_style(10.0, 10.0));
        world.add_component(e, Node::default());

        schedule.run(&mut world, 0.016);
        {
            let ctx = world.get_resource::<UiContext>().unwrap();
            assert!(ctx.is_tracked(e), "node mapped after first frame");
            assert_eq!(ctx.tracked_count(), 1);
            assert_eq!(ctx.node_count(), 1);
        }

        // Dropping Style removes the entity from the styled set; the next frame's
        // cleanup pass must evict its layout node and mapping (no leak).
        world.remove_component::<Style>(e);
        schedule.run(&mut world, 0.016);
        {
            let ctx = world.get_resource::<UiContext>().unwrap();
            assert!(!ctx.is_tracked(e), "mapping evicted");
            assert_eq!(ctx.tracked_count(), 0);
            assert_eq!(ctx.node_count(), 0, "layout node freed");
        }
    }

    #[test]
    fn interaction_state_machine_tracks_pointer_and_button() {
        let (mut world, mut schedule) = make_world();
        // Button with a directly-set Node (no Style, so the layout system leaves
        // its geometry untouched) spanning [100,150) x [100,130).
        let btn = world.spawn();
        world.add_component(
            btn,
            Node {
                position: Vec2::new(100.0, 100.0),
                size: Vec2::new(50.0, 30.0),
                visible: true,
                ..Default::default()
            },
        );
        world.add_component(btn, Interaction::None);

        let interaction = |world: &World| *world.query::<&Interaction>().get(btn).unwrap();

        // Pointer outside the box -> None.
        world
            .get_resource_mut::<Input>()
            .unwrap()
            .set_mouse_position(10.0, 10.0);
        schedule.run(&mut world, 0.016);
        assert_eq!(interaction(&world), Interaction::None);

        // Pointer inside, button up -> Hovered.
        world
            .get_resource_mut::<Input>()
            .unwrap()
            .set_mouse_position(120.0, 110.0);
        schedule.run(&mut world, 0.016);
        assert_eq!(interaction(&world), Interaction::Hovered);

        // Pointer inside, left button down -> Pressed.
        {
            let mut input = world.get_resource_mut::<Input>().unwrap();
            input.set_mouse_position(120.0, 110.0);
            input.on_mouse_button_pressed(0);
        }
        schedule.run(&mut world, 0.016);
        assert_eq!(interaction(&world), Interaction::Pressed);

        // Release and move out -> the state is recomputed from scratch, back to
        // None. (Reset the Input wholesale: without a per-frame begin_frame the
        // "just pressed" latch would otherwise keep the button marked pressed.)
        {
            let mut input = world.get_resource_mut::<Input>().unwrap();
            *input = Input::new();
            input.set_mouse_position(0.0, 0.0);
        }
        schedule.run(&mut world, 0.016);
        assert_eq!(interaction(&world), Interaction::None);
    }

    #[test]
    fn hovering_one_element_does_not_affect_a_disjoint_element() {
        let (mut world, mut schedule) = make_world();
        let a = world.spawn();
        world.add_component(
            a,
            Node {
                position: Vec2::new(0.0, 0.0),
                size: Vec2::new(50.0, 50.0),
                visible: true,
                ..Default::default()
            },
        );
        world.add_component(a, Interaction::None);

        let b = world.spawn();
        world.add_component(
            b,
            Node {
                position: Vec2::new(100.0, 0.0),
                size: Vec2::new(50.0, 50.0),
                visible: true,
                ..Default::default()
            },
        );
        world.add_component(b, Interaction::None);

        // Pointer over `a` only.
        world
            .get_resource_mut::<Input>()
            .unwrap()
            .set_mouse_position(25.0, 25.0);
        schedule.run(&mut world, 0.016);

        assert_eq!(
            *world.query::<&Interaction>().get(a).unwrap(),
            Interaction::Hovered
        );
        assert_eq!(
            *world.query::<&Interaction>().get(b).unwrap(),
            Interaction::None
        );
    }
}
