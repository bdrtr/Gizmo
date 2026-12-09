use gizmo_core::Entity;
// Fx, not SipHash: every node's entity is looked up here every frame.
use gizmo_math::Vec2;
use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};
use taffy::geometry::{Rect as TaffyRect, Size as TaffySize};
use taffy::style::{
    AlignContent as TaffyAlignContent, AlignItems as TaffyAlignItems, Dimension,
    Display as TaffyDisplay, FlexDirection as TaffyFlexDirection, FlexWrap as TaffyFlexWrap,
    LengthPercentage, LengthPercentageAuto, Position as TaffyPosition, Style as TaffyStyle,
};
use taffy::{AvailableSpace, NodeId, TaffyTree};

use crate::components::{
    AlignContent, AlignItems, Display, FlexDirection, FlexWrap, GridPlacement, GridTrack,
    GridTracks, PositionType, Style, UiRect, Val,
};
use taffy::geometry::Line as TaffyLine;
use taffy::style::{
    GridPlacement as TaffyGridPlacement, GridTemplateComponent, TrackSizingFunction,
};
use taffy::style_helpers::{auto, fr, length, line, percent, span};

/// Shared layout state for the UI, stored as a resource.
///
/// This is **the only place in the crate that knows about `taffy`**. It owns the
/// layout tree, the entity-id → tree-node mapping, and the current window size
/// used as the available space for root nodes. The tree and the mapping are
/// private on purpose: exposing them would put `taffy` types back into this
/// crate's public API, which is exactly what the POD [`Style`] change removed.
/// Read the results through [`UiContext::relative_layout`], or — for absolute
/// window coordinates — through the `Node` component the layout system writes.
pub struct UiContext {
    /// The taffy layout tree backing all UI nodes; a leaf's context is its [`ContentSize`](crate::ContentSize).
    taffy: TaffyTree<Vec2>,
    /// Mapping from entity id to its corresponding taffy node.
    entity_to_node: HashMap<Entity, NodeId>,
    /// The entities whose node was last given children — a node that goes from some to none is
    /// renewed (see [`Self::set_children`]), and its children may already have been taken by
    /// [`Self::retain_entities`] removing them.
    with_children: HashSet<Entity>,
    /// Size of the window, used as available space for root layout.
    pub window_size: Vec2,
}

// SAFETY: `TaffyTree` is `!Send + !Sync` for exactly one reason — it stores
// `NodeData`, which embeds `taffy::Style`, which embeds `CompactLength`'s
// `*const ()` tagged-pointer union. Every `CompactLength` that can ever enter
// this tree is produced by `UiContext::to_taffy_style` below, and that function
// calls only `length()`, `percent()`, `fr()` and `auto()` — never `calc()`, the sole
// constructor of the pointer variant (`fr` is a number and a tag, like `length`). So the union in this tree only ever holds
// an `f32` plus a tag: plain data, no interior mutability, no provenance,
// nothing to race on.
//
// This invariant is now **local to this file**, which is the point of the
// A3-followup change. Previously the component stored a user-supplied
// `taffy::Style` and the argument had to lean on taffy's `calc` feature being
// off — a Cargo feature the dependent crate cannot observe, and which any other
// crate in the user's graph could switch back on. Today the public [`Style`] is
// POD with no `calc` variant, so even with `calc` compiled in there is no path
// from safe code to a pointer-tagged length in this tree.
// `no_length_conversion_produces_a_calc_tagged_value` below asserts the tags.
//
// The remaining fields (`HashMap<Entity, NodeId>`, `Vec2`) are plain data.
// `UiContext` is stored as a `World` resource, which requires `Send + Sync`.
unsafe impl Send for UiContext {}
// SAFETY: see the `Send` impl above — same invariant.
unsafe impl Sync for UiContext {}

impl Default for UiContext {
    fn default() -> Self {
        Self::new()
    }
}

/// Converts a [`GridTrack`] to a taffy track size.
fn to_track(track: GridTrack) -> TrackSizingFunction {
    match track {
        GridTrack::Px(px) => length(px),
        GridTrack::Percent(pct) => percent(pct / 100.0),
        GridTrack::Fr(share) => fr(share.max(0.0)),
        GridTrack::Auto => auto(),
    }
}

/// The implicit-track size: taffy's empty list *is* auto, so `Auto` stays empty and the default
/// style still converts to taffy's default.
fn to_auto_tracks(track: GridTrack) -> Vec<TrackSizingFunction> {
    if track == GridTrack::Auto {
        Vec::new()
    } else {
        vec![to_track(track)]
    }
}

/// Converts [`GridTracks`] to a taffy template, one track each.
fn to_template(tracks: &GridTracks) -> Vec<GridTemplateComponent<String>> {
    tracks
        .as_slice()
        .iter()
        .map(|&t| GridTemplateComponent::Single(to_track(t)))
        .collect()
}

/// Converts a [`GridPlacement`] to taffy's start/end pair.
fn to_placement(placement: GridPlacement) -> TaffyLine<TaffyGridPlacement<String>> {
    let auto = TaffyGridPlacement::Auto;
    match placement {
        GridPlacement::Auto => TaffyLine {
            start: auto.clone(),
            end: auto,
        },
        GridPlacement::Line(l) => TaffyLine {
            start: line(l),
            end: auto,
        },
        GridPlacement::Span(n) => TaffyLine {
            start: span(n.max(1)),
            end: auto,
        },
        GridPlacement::LineSpan(l, n) => TaffyLine {
            start: line(l),
            end: span(n.max(1)),
        },
    }
}

/// Converts a [`Val`] to a taffy [`Dimension`] (sizes, `flex_basis`).
fn to_dimension(val: Val) -> Dimension {
    match val {
        Val::Auto => Dimension::auto(),
        Val::Px(px) => Dimension::length(px),
        // taffy percentages are a 0.0..=1.0 fraction; `Val::Percent` is the CSS
        // 0.0..=100.0 scale. This division is the whole difference.
        Val::Percent(pct) => Dimension::percent(pct / 100.0),
    }
}

/// Converts a [`Val`] to a taffy [`LengthPercentageAuto`] (inset, margin).
fn to_length_percentage_auto(val: Val) -> LengthPercentageAuto {
    match val {
        Val::Auto => LengthPercentageAuto::auto(),
        Val::Px(px) => LengthPercentageAuto::length(px),
        Val::Percent(pct) => LengthPercentageAuto::percent(pct / 100.0),
    }
}

/// Converts a [`Val`] to a taffy [`LengthPercentage`] (padding, border, gap).
///
/// These CSS properties have no `auto`, so [`Val::Auto`] collapses to zero —
/// documented on the corresponding [`Style`] fields.
fn to_length_percentage(val: Val) -> LengthPercentage {
    match val {
        Val::Auto => LengthPercentage::length(0.0),
        Val::Px(px) => LengthPercentage::length(px),
        Val::Percent(pct) => LengthPercentage::percent(pct / 100.0),
    }
}

fn rect_length_percentage_auto(rect: UiRect) -> TaffyRect<LengthPercentageAuto> {
    TaffyRect {
        left: to_length_percentage_auto(rect.left),
        right: to_length_percentage_auto(rect.right),
        top: to_length_percentage_auto(rect.top),
        bottom: to_length_percentage_auto(rect.bottom),
    }
}

fn rect_length_percentage(rect: UiRect) -> TaffyRect<LengthPercentage> {
    TaffyRect {
        left: to_length_percentage(rect.left),
        right: to_length_percentage(rect.right),
        top: to_length_percentage(rect.top),
        bottom: to_length_percentage(rect.bottom),
    }
}

fn to_align_items(value: AlignItems) -> TaffyAlignItems {
    match value {
        AlignItems::Start => TaffyAlignItems::START,
        AlignItems::End => TaffyAlignItems::END,
        AlignItems::FlexStart => TaffyAlignItems::FLEX_START,
        AlignItems::FlexEnd => TaffyAlignItems::FLEX_END,
        AlignItems::Center => TaffyAlignItems::CENTER,
        AlignItems::Baseline => TaffyAlignItems::BASELINE,
        AlignItems::Stretch => TaffyAlignItems::STRETCH,
    }
}

fn to_align_content(value: AlignContent) -> TaffyAlignContent {
    match value {
        AlignContent::Start => TaffyAlignContent::START,
        AlignContent::End => TaffyAlignContent::END,
        AlignContent::FlexStart => TaffyAlignContent::FLEX_START,
        AlignContent::FlexEnd => TaffyAlignContent::FLEX_END,
        AlignContent::Center => TaffyAlignContent::CENTER,
        AlignContent::Stretch => TaffyAlignContent::STRETCH,
        AlignContent::SpaceBetween => TaffyAlignContent::SPACE_BETWEEN,
        AlignContent::SpaceEvenly => TaffyAlignContent::SPACE_EVENLY,
        AlignContent::SpaceAround => TaffyAlignContent::SPACE_AROUND,
    }
}

impl UiContext {
    /// Creates an empty [`UiContext`] with a default window size.
    pub fn new() -> Self {
        Self {
            taffy: TaffyTree::new(),
            entity_to_node: HashMap::default(),
            with_children: HashSet::default(),
            window_size: Vec2::new(1280.0, 720.0), // Default window size
        }
    }

    /// Translates the POD [`Style`] component into the `taffy` style used by the
    /// layout algorithm.
    ///
    /// This is the crate's taffy boundary: it is the only function that names a
    /// taffy style type, and every field the component does not model is left at
    /// `taffy`'s own default (see the "Not modelled" section of [`Style`]).
    fn to_taffy_style(style: &Style) -> TaffyStyle {
        TaffyStyle {
            display: match style.display {
                Display::Flex => TaffyDisplay::Flex,
                Display::Block => TaffyDisplay::Block,
                Display::None => TaffyDisplay::None,
                Display::Grid => TaffyDisplay::Grid,
            },
            position: match style.position_type {
                PositionType::Relative => TaffyPosition::Relative,
                PositionType::Absolute => TaffyPosition::Absolute,
            },
            inset: rect_length_percentage_auto(style.inset),

            size: TaffySize {
                width: to_dimension(style.width),
                height: to_dimension(style.height),
            },
            min_size: TaffySize {
                width: to_length_percentage_auto(style.min_width),
                height: to_length_percentage_auto(style.min_height),
            },
            max_size: TaffySize {
                width: to_length_percentage_auto(style.max_width),
                height: to_length_percentage_auto(style.max_height),
            },
            aspect_ratio: style.aspect_ratio,

            margin: rect_length_percentage_auto(style.margin),
            padding: rect_length_percentage(style.padding),
            border: rect_length_percentage(style.border),

            // (unset: the layout mode's own default, CSS's `normal`)
            align_items: style
                .align_items
                .map_or(TaffyAlignItems::NORMAL, to_align_items),
            align_self: style.align_self.map(to_align_items),
            align_content: style
                .align_content
                .map_or(TaffyAlignContent::NORMAL, to_align_content),
            justify_content: style
                .justify_content
                .map_or(TaffyAlignContent::NORMAL, to_align_content),

            flex_direction: match style.flex_direction {
                FlexDirection::Row => TaffyFlexDirection::Row,
                FlexDirection::Column => TaffyFlexDirection::Column,
                FlexDirection::RowReverse => TaffyFlexDirection::RowReverse,
                FlexDirection::ColumnReverse => TaffyFlexDirection::ColumnReverse,
            },
            flex_wrap: match style.flex_wrap {
                FlexWrap::NoWrap => TaffyFlexWrap::NoWrap,
                FlexWrap::Wrap => TaffyFlexWrap::Wrap,
                FlexWrap::WrapReverse => TaffyFlexWrap::WrapReverse,
            },
            flex_grow: style.flex_grow,
            flex_shrink: style.flex_shrink,
            flex_basis: to_dimension(style.flex_basis),

            // taffy packs both gaps into one `Size`: width is the *column* gap
            // (horizontal), height the *row* gap (vertical).
            gap: TaffySize {
                width: to_length_percentage(style.column_gap),
                height: to_length_percentage(style.row_gap),
            },

            grid_template_columns: to_template(&style.grid_template_columns),
            grid_template_rows: to_template(&style.grid_template_rows),
            grid_auto_columns: to_auto_tracks(style.grid_auto_columns),
            grid_auto_rows: to_auto_tracks(style.grid_auto_rows),
            grid_column: to_placement(style.grid_column),
            grid_row: to_placement(style.grid_row),

            ..TaffyStyle::DEFAULT
        }
    }

    /// Creates the layout node for `entity` if it has none, or pushes the
    /// current [`Style`] into the existing one.
    ///
    /// Errors from taffy are swallowed: on the rare allocation/insertion failure
    /// the entity is skipped for this frame and retried on the next one, which
    /// is safe because every read path goes through [`Self::relative_layout`].
    pub(crate) fn sync_style(&mut self, entity: Entity, style: &Style) {
        let taffy_style = Self::to_taffy_style(style);
        match self.entity_to_node.get(&entity) {
            // Only a change reaches the tree: taffy marks a node it is given a style for as changed, and its
            // ancestors with it, and lays them out again — so writing every node's style every frame laid the
            // whole UI out again every frame, changed or not (Aevum's HUD on a phone: a tenth of the main
            // thread, 2026-12-01).
            Some(&node_id) => {
                if self.taffy.style(node_id).ok() != Some(&taffy_style) {
                    let _ = self.taffy.set_style(node_id, taffy_style);
                }
            }
            None => {
                if let Ok(node_id) = self.taffy.new_leaf(taffy_style) {
                    self.entity_to_node.insert(entity, node_id);
                }
            }
        }
    }

    /// A scroll container with a classic scrollbar ([`Scroll::bar`](crate::Scroll::bar)): `Some(w)`
    /// lays its content out `w` narrower beside the shown bar (`overflow-y: scroll`), `Some(0.0)`
    /// with none shown — clipping either way, so its automatic minimum size is zero, as CSS's
    /// `overflow: auto` makes it. `None` leaves the node as its [`Style`] says.
    pub(crate) fn sync_scrollbar(&mut self, entity: Entity, gutter: Option<f32>) {
        let Some(&node_id) = self.entity_to_node.get(&entity) else {
            return;
        };
        let Some(gutter) = gutter else { return };
        let Ok(mut style) = self.taffy.style(node_id).cloned() else {
            return;
        };
        let y = if gutter > 0.0 {
            taffy::style::Overflow::Scroll
        } else {
            taffy::style::Overflow::Hidden
        };
        let want = taffy::geometry::Point {
            x: taffy::style::Overflow::Hidden,
            y,
        };
        if style.overflow != want || style.scrollbar_width != gutter {
            style.overflow = want;
            style.scrollbar_width = gutter;
            let _ = self.taffy.set_style(node_id, style);
        }
    }

    /// Gives `entity`'s layout node the size of its content ([`ContentSize`](crate::ContentSize)), or
    /// takes it away; only a change reaches the tree.
    pub(crate) fn sync_content(&mut self, entity: Entity, content: Option<Vec2>) {
        let Some(&node_id) = self.entity_to_node.get(&entity) else {
            return;
        };
        if self.taffy.get_node_context(node_id).copied() != content {
            let _ = self.taffy.set_node_context(node_id, content);
        }
    }

    /// Drops the layout nodes of every tracked entity that is not in `keep`.
    pub(crate) fn retain_entities(&mut self, keep: &HashSet<Entity>) {
        let stale: Vec<(Entity, NodeId)> = self
            .entity_to_node
            .iter()
            .filter(|(entity, _)| !keep.contains(*entity))
            .map(|(&entity, &node_id)| (entity, node_id))
            .collect();
        for (entity, node_id) in stale {
            // (its node may have been renewed meanwhile, as a hidden box that listed another)
            let node_id = self.entity_to_node.get(&entity).copied().unwrap_or(node_id);
            self.unlist(node_id);
            let _ = self.taffy.remove(node_id);
            self.entity_to_node.remove(&entity);
            self.with_children.remove(&entity);
        }
    }

    /// Renews every hidden box that still lists `node` among the absolutely placed boxes it
    /// positioned (taffy's "hoisted" children), before `node` goes.
    ///
    /// taffy's rounding pass reaches an absolutely placed box only through that list, and walks it
    /// for hidden boxes too. A box laid out again writes its list afresh, but a hidden one
    /// (`Display::None`, or inside one) goes through taffy's hidden path, which leaves the list as
    /// the last visible layout wrote it: once a box on it is removed, the rounding pass walks into a
    /// node that is gone and panics ("invalid SlotMap key used"). A renewed box lists nothing.
    fn unlist(&mut self, node: NodeId) {
        while let Some(holder) = self.stale_holder(node) {
            if self.renew(holder, None, false).is_none() {
                break;
            }
        }
    }

    /// The nearest hidden box above `node` that lists it as a box it positioned.
    fn stale_holder(&self, node: NodeId) -> Option<NodeId> {
        let mut above = Vec::new();
        let mut at = self.taffy.parent(node);
        while let Some(p) = at {
            above.push(p);
            at = self.taffy.parent(p);
        }
        // (from the top: everything below a hidden box is laid out as hidden)
        let mut hidden = false;
        let mut found = None;
        for &a in above.iter().rev() {
            hidden |= self
                .taffy
                .style(a)
                .is_ok_and(|s| s.display == taffy::Display::None);
            if hidden
                && self
                    .taffy
                    .hoisted_children(a)
                    .is_ok_and(|l| l.contains(&node))
            {
                found = Some(a);
            }
        }
        found
    }

    /// Replaces `entity`'s children in the layout tree. Child ids with no layout
    /// node of their own are skipped; a no-op if `entity` itself is untracked.
    ///
    /// A node that loses all of its children is replaced by a fresh leaf — same style and content
    /// size, same place under its parent. taffy 0.16 lays a childless node out as a leaf, and that
    /// path leaves in place the list of absolute descendants the node positioned last time (its
    /// "hoisted" children): the rounding pass then walks into nodes that are gone and panics
    /// ("invalid SlotMap key used"). taffy's flexbox clears that list for a childless container,
    /// but its dispatch never sends one there.
    pub(crate) fn set_children(&mut self, entity: Entity, children: &[Entity]) {
        let Some(&node_id) = self.entity_to_node.get(&entity) else {
            return;
        };
        let taffy_children: Vec<NodeId> = children
            .iter()
            .filter_map(|child| self.entity_to_node.get(child).copied())
            .collect();
        if taffy_children.is_empty() {
            if self.with_children.remove(&entity) {
                self.renew(node_id, Some(entity), true);
                return;
            }
        } else {
            self.with_children.insert(entity);
        }
        // (only a change: taffy lays a node it is given children for out again, as for a style)
        if self.taffy.children(node_id).ok().as_deref() != Some(&taffy_children[..]) {
            let _ = self.taffy.set_children(node_id, &taffy_children);
        }
    }

    /// Replaces the node `old` (`entity`'s, if known) with a new one of the same style and content
    /// size, at the same index under the same parent, and with the children that are still its own
    /// unless `leaf`. A new node lists no absolutely placed boxes. (See [`Self::set_children`] and
    /// [`Self::unlist`] for why.)
    fn renew(&mut self, old: NodeId, entity: Option<Entity>, leaf: bool) -> Option<NodeId> {
        // (first: renewing a hidden box above may move `old` under a new parent)
        self.unlist(old);
        let style = self.taffy.style(old).ok()?.clone();
        let content = self.taffy.get_node_context(old).copied();
        let mut kids = if leaf {
            Vec::new()
        } else {
            self.taffy.children(old).unwrap_or_default()
        };
        kids.retain(|&k| self.taffy.parent(k) == Some(old));
        let place = self.taffy.parent(old).and_then(|p| {
            let kids = self.taffy.children(p).ok()?;
            Some((p, kids.iter().position(|&k| k == old)?))
        });
        let entity = entity.or_else(|| {
            self.entity_to_node
                .iter()
                .find_map(|(&e, &n)| (n == old).then_some(e))
        });
        let _ = self.taffy.remove(old);
        if let Some(e) = entity {
            self.entity_to_node.remove(&e);
        }
        let new = self.taffy.new_with_children(style, &kids).ok()?;
        if content.is_some() {
            let _ = self.taffy.set_node_context(new, content);
        }
        if let Some((parent, index)) = place {
            let _ = self.taffy.insert_child_at_index(parent, index, new);
        }
        if let Some(e) = entity {
            self.entity_to_node.insert(e, new);
        }
        Some(new)
    }

    /// Computes layout for the subtree rooted at `entity`, against the current
    /// [`UiContext::window_size`] as available space.
    #[cfg(test)]
    pub(crate) fn compute_root_layout(&mut self, entity: Entity) {
        self.compute_root_layout_in(entity, self.window_size);
    }

    /// The same against `room` (layout pixels) as available space: the part of the window a
    /// [`SafeAreaRoot`](crate::SafeAreaRoot) is laid out in.
    pub(crate) fn compute_root_layout_in(&mut self, entity: Entity, room: Vec2) {
        let Some(&node_id) = self.entity_to_node.get(&entity) else {
            return;
        };
        let available_space = TaffySize {
            width: AvailableSpace::Definite(room.x),
            height: AvailableSpace::Definite(room.y),
        };
        // A leaf with a content size is as big as it on every side the style leaves `Auto`; one
        // without measures zero, as a taffy leaf with no measure does.
        let _ = self.taffy.compute_layout_with_measure(
            node_id,
            available_space,
            |inputs, _node, content, style| {
                let c = content.map_or(Vec2::ZERO, |c| *c);
                taffy::compute_leaf_layout(
                    inputs,
                    style,
                    |_, _| 0.0,
                    |known, _available| TaffySize {
                        width: known.width.unwrap_or(c.x),
                        height: known.height.unwrap_or(c.y),
                    },
                )
            },
        );
    }

    /// The last computed `(size, position)` of `entity`, in pixels.
    ///
    /// The position is **parent-relative**, straight out of the layout
    /// algorithm. The `Node` component written by the layout system holds the
    /// *absolute* window position instead; that is the one hit-testing uses.
    pub fn relative_layout(&self, entity: Entity) -> Option<(Vec2, Vec2)> {
        let &node_id = self.entity_to_node.get(&entity)?;
        let layout = self.taffy.layout(node_id).ok()?;
        Some((
            Vec2::new(layout.size.width, layout.size.height),
            Vec2::new(layout.location.x, layout.location.y),
        ))
    }

    /// The padding plus border of `entity` from the last layout, layout pixels: left, top, right,
    /// bottom.
    pub(crate) fn insets(&self, entity: Entity) -> gizmo_math::Vec4 {
        let Some(layout) = self
            .entity_to_node
            .get(&entity)
            .and_then(|&n| self.taffy.layout(n).ok())
        else {
            return gizmo_math::Vec4::ZERO;
        };
        gizmo_math::Vec4::new(
            layout.padding.left + layout.border.left,
            layout.padding.top + layout.border.top,
            layout.padding.right + layout.border.right,
            layout.padding.bottom + layout.border.bottom,
        )
    }

    /// The border widths of `entity` from the last layout: left, top, right, bottom.
    pub(crate) fn borders(&self, entity: Entity) -> gizmo_math::Vec4 {
        self.entity_to_node
            .get(&entity)
            .and_then(|&n| self.taffy.layout(n).ok())
            .map_or(gizmo_math::Vec4::ZERO, |l| {
                gizmo_math::Vec4::new(l.border.left, l.border.top, l.border.right, l.border.bottom)
            })
    }

    /// The right and bottom padding plus border of `entity` from the last layout — the room a
    /// scrolled-to-the-end list keeps below its last row, as it keeps above its first.
    pub(crate) fn inner_end(&self, entity: Entity) -> Vec2 {
        let Some(layout) = self
            .entity_to_node
            .get(&entity)
            .and_then(|&n| self.taffy.layout(n).ok())
        else {
            return Vec2::ZERO;
        };
        Vec2::new(
            layout.padding.right + layout.border.right,
            layout.padding.bottom + layout.border.bottom,
        )
    }

    /// Where `entity`'s margin box ends — its bottom-right corner plus its right and bottom margins —
    /// relative to its parent, from the last layout: how far it reaches into a scroll container's
    /// scrollable overflow. (CSS counts an in-flow flex or grid item's margin there, so a list's last
    /// row keeps its bottom margin below it at the end of the scroll.)
    pub(crate) fn margin_end(&self, entity: Entity) -> Option<Vec2> {
        let layout = self
            .entity_to_node
            .get(&entity)
            .and_then(|&n| self.taffy.layout(n).ok())?;
        Some(Vec2::new(
            layout.location.x + layout.size.width + layout.margin.right.max(0.0),
            layout.location.y + layout.size.height + layout.margin.bottom.max(0.0),
        ))
    }

    /// Whether `entity` currently has a layout node.
    pub fn is_tracked(&self, entity: Entity) -> bool {
        self.entity_to_node.contains_key(&entity)
    }

    /// How many entities currently have a layout node.
    pub fn tracked_count(&self) -> usize {
        self.entity_to_node.len()
    }

    /// How many nodes the layout tree holds — including any not reachable from
    /// an entity. Should track [`Self::tracked_count`]; a divergence means the
    /// tree is leaking nodes.
    pub fn node_count(&self) -> usize {
        self.taffy.total_node_count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gizmo_core::Entity;
    use taffy::style::CompactLength;

    /// The two `unsafe impl`s above are still load-bearing, and this is the only
    /// place left that says so.
    ///
    /// `Style`'s pair went away with the POD rewrite, but `UiContext` owns a
    /// `TaffyTree` and stays structurally `!Send + !Sync`; it is inserted with
    /// `World::insert_resource`, whose bound is `T: Send + Sync + 'static`, so
    /// deleting either impl breaks the build. The predecessor of this assertion
    /// lived in `components.rs` as `style_and_ui_context_are_send_and_sync`; the
    /// rewrite narrowed that test to `Style` and dropped the `UiContext` half,
    /// which left the remaining `unsafe` with nothing asserting it in-file.
    #[test]
    fn ui_context_is_send_and_sync_via_the_unsafe_impls() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<UiContext>();
    }

    #[test]
    fn fresh_context_is_empty_with_documented_fallback_size() {
        // A brand-new context must carry no nodes and no entity mapping — the
        // layout system relies on this to (re)build the taffy tree from scratch.
        let ctx = UiContext::new();
        assert_eq!(ctx.tracked_count(), 0, "no entity mapping yet");
        assert_eq!(ctx.node_count(), 0, "no taffy nodes yet");
        // The 1280x720 fallback is load-bearing: it is the available space used
        // for root layout until a real WindowInfo resize updates window_size.
        assert_eq!(ctx.window_size, Vec2::new(1280.0, 720.0));
    }

    #[test]
    fn default_matches_new() {
        // `Default` is documented as delegating to `new`; the observable empty
        // state and fallback size must be identical.
        let d = UiContext::default();
        let n = UiContext::new();
        assert_eq!(d.window_size, n.window_size);
        assert_eq!(d.tracked_count(), n.tracked_count());
        assert_eq!(d.node_count(), n.node_count());
    }

    /// The default POD style must convert to taffy's own default style, field
    /// for field. This is the cheapest possible guard against the conversion
    /// silently changing a default that the component does not set explicitly —
    /// `flex_shrink`, `inset: auto`, `margin: zero`, `box_sizing`, and every
    /// unmodelled field left to `..TaffyStyle::DEFAULT`.
    #[test]
    fn default_pod_style_converts_to_taffy_default() {
        // (but `relative`: taffy 0.16's default is CSS's `static`, which is no containing block — our absolute
        // children are placed in their parent, as they always were)
        assert_eq!(
            UiContext::to_taffy_style(&Style::DEFAULT),
            TaffyStyle {
                position: TaffyPosition::Relative,
                ..TaffyStyle::DEFAULT
            }
        );
    }

    /// Pins the auto / percent / px distinction across all three taffy length
    /// types, including the two places the mapping is *not* the identity:
    /// `Val::Percent` divides by 100 (CSS scale → taffy fraction), and
    /// `Val::Auto` collapses to zero for padding/border/gap, which have no
    /// `auto` in CSS.
    #[test]
    fn val_auto_percent_and_px_map_to_distinct_taffy_lengths() {
        // Dimension (sizes, flex_basis)
        assert_eq!(to_dimension(Val::Auto), Dimension::auto());
        assert_eq!(to_dimension(Val::Px(120.0)), Dimension::length(120.0));
        assert_eq!(to_dimension(Val::Percent(50.0)), Dimension::percent(0.5));
        assert_eq!(to_dimension(Val::Percent(100.0)), Dimension::percent(1.0));
        // The three are genuinely different values, not the same thing spelled
        // three ways — a conversion that mapped everything to `auto` would pass
        // the first assertion alone.
        assert_ne!(to_dimension(Val::Auto), to_dimension(Val::Px(0.0)));
        assert_ne!(
            to_dimension(Val::Px(50.0)),
            to_dimension(Val::Percent(50.0))
        );

        // LengthPercentageAuto (inset, margin) keeps `auto`.
        assert_eq!(
            to_length_percentage_auto(Val::Auto),
            LengthPercentageAuto::auto()
        );
        assert_eq!(
            to_length_percentage_auto(Val::Px(8.0)),
            LengthPercentageAuto::length(8.0)
        );
        assert_eq!(
            to_length_percentage_auto(Val::Percent(25.0)),
            LengthPercentageAuto::percent(0.25)
        );

        // LengthPercentage (padding, border, gap) has no `auto`: it becomes zero.
        assert_eq!(
            to_length_percentage(Val::Auto),
            LengthPercentage::length(0.0)
        );
        assert_eq!(
            to_length_percentage(Val::Px(8.0)),
            LengthPercentage::length(8.0)
        );
        assert_eq!(
            to_length_percentage(Val::Percent(25.0)),
            LengthPercentage::percent(0.25)
        );
    }

    /// The soundness argument for the two `unsafe impl`s above is that no
    /// `CompactLength` in this tree can ever be the pointer-tagged `calc()`
    /// variant. That used to rest on taffy's `calc` Cargo feature being off —
    /// unobservable from here, and re-enabled by any other crate in the graph.
    /// Now it rests on this conversion, so assert it directly: every length the
    /// conversion can emit carries a plain length / percent / auto tag.
    ///
    /// (This replaces the old `calc_invariant_is_documented_not_enforced` test
    /// in `components.rs`, which could only restate the caveat because the
    /// component handed taffy a style it did not build.)
    #[test]
    fn no_length_conversion_produces_a_calc_tagged_value() {
        let plain = [
            CompactLength::LENGTH_TAG,
            CompactLength::PERCENT_TAG,
            CompactLength::AUTO_TAG,
        ];
        for val in [
            Val::Auto,
            Val::Px(0.0),
            Val::Px(-3.5),
            Val::Percent(0.0),
            Val::Percent(100.0),
        ] {
            assert!(
                plain.contains(&to_dimension(val).into_raw().tag()),
                "Dimension from {val:?} is not a plain length"
            );
            assert!(
                plain.contains(&to_length_percentage_auto(val).into_raw().tag()),
                "LengthPercentageAuto from {val:?} is not a plain length"
            );
            assert!(
                plain.contains(&to_length_percentage(val).into_raw().tag()),
                "LengthPercentage from {val:?} is not a plain length"
            );
        }
    }

    /// The POD style must drive taffy to exactly the layout the equivalent
    /// hand-written `taffy::Style` produces. Builds the same three-node tree
    /// twice — once through `UiContext` from POD styles, once directly from
    /// taffy styles — and compares every computed box.
    ///
    /// Exercises sizing (px + percent), padding, and the flex settings
    /// (`flex_direction`, `flex_grow`, `column_gap`), i.e. the fields most
    /// likely to be mis-wired in the conversion.
    #[test]
    fn pod_style_computes_the_same_layout_as_the_equivalent_taffy_style() {
        let pod_parent = Style {
            width: Val::Px(400.0),
            height: Val::Px(200.0),
            padding: UiRect::new(Val::Px(10.0), Val::Px(5.0), Val::Px(20.0), Val::Px(0.0)),
            flex_direction: FlexDirection::Row,
            column_gap: Val::Px(12.0),
            ..Default::default()
        };
        let pod_fixed = Style {
            width: Val::Px(80.0),
            height: Val::Percent(50.0),
            ..Default::default()
        };
        let pod_grower = Style {
            flex_grow: 1.0,
            height: Val::Px(30.0),
            ..Default::default()
        };

        let taffy_parent = TaffyStyle {
            size: TaffySize {
                width: Dimension::length(400.0),
                height: Dimension::length(200.0),
            },
            padding: TaffyRect {
                left: LengthPercentage::length(10.0),
                right: LengthPercentage::length(5.0),
                top: LengthPercentage::length(20.0),
                bottom: LengthPercentage::length(0.0),
            },
            flex_direction: TaffyFlexDirection::Row,
            gap: TaffySize {
                width: LengthPercentage::length(12.0),
                height: LengthPercentage::length(0.0),
            },
            ..TaffyStyle::DEFAULT
        };
        let taffy_fixed = TaffyStyle {
            size: TaffySize {
                width: Dimension::length(80.0),
                height: Dimension::percent(0.5),
            },
            ..TaffyStyle::DEFAULT
        };
        let taffy_grower = TaffyStyle {
            flex_grow: 1.0,
            size: TaffySize {
                width: Dimension::auto(),
                height: Dimension::length(30.0),
            },
            ..TaffyStyle::DEFAULT
        };

        // Path A: the production path — POD styles through UiContext.
        let mut ctx = UiContext::new();
        ctx.window_size = Vec2::new(1024.0, 768.0);
        ctx.sync_style(Entity::new(1, 0), &pod_parent);
        ctx.sync_style(Entity::new(2, 0), &pod_fixed);
        ctx.sync_style(Entity::new(3, 0), &pod_grower);
        ctx.set_children(Entity::new(1, 0), &[Entity::new(2, 0), Entity::new(3, 0)]);
        ctx.compute_root_layout(Entity::new(1, 0));

        // Path B: a raw taffy tree built from the hand-written styles.
        let mut raw: TaffyTree = TaffyTree::new();
        let raw_fixed = raw.new_leaf(taffy_fixed).unwrap();
        let raw_grower = raw.new_leaf(taffy_grower).unwrap();
        let raw_parent = raw
            .new_with_children(taffy_parent, &[raw_fixed, raw_grower])
            .unwrap();
        raw.compute_layout(
            raw_parent,
            TaffySize {
                width: AvailableSpace::Definite(1024.0),
                height: AvailableSpace::Definite(768.0),
            },
        )
        .unwrap();

        for (entity, raw_node, name) in [
            (Entity::new(1, 0), raw_parent, "parent"),
            (Entity::new(2, 0), raw_fixed, "fixed"),
            (Entity::new(3, 0), raw_grower, "grower"),
        ] {
            let (size, pos) = ctx.relative_layout(entity).expect("laid out");
            let expected = raw.layout(raw_node).unwrap();
            assert_eq!(
                (size.x, size.y),
                (expected.size.width, expected.size.height),
                "{name} size"
            );
            assert_eq!(
                (pos.x, pos.y),
                (expected.location.x, expected.location.y),
                "{name} position"
            );
        }

        // Guard against the whole assertion being vacuous: the flex settings must
        // actually have done something. `grower` fills the leftover main-axis
        // space, so it is wider than nothing and the two children do not overlap.
        let (fixed_size, fixed_pos) = ctx.relative_layout(Entity::new(2, 0)).unwrap();
        let (grower_size, grower_pos) = ctx.relative_layout(Entity::new(3, 0)).unwrap();
        // 80px wide; the height is 50% of the parent's *content* box, which is
        // 200px minus the 20px top padding = 180px, so 90px.
        assert_eq!(fixed_size, Vec2::new(80.0, 90.0));
        assert_eq!(
            fixed_pos,
            Vec2::new(10.0, 20.0),
            "pushed in by the parent's left/top padding"
        );
        assert!(
            grower_size.x > 0.0,
            "flex_grow child must take the leftover width"
        );
        assert_eq!(
            grower_pos.x,
            fixed_pos.x + fixed_size.x + 12.0,
            "column_gap must sit between the two children"
        );
    }

    #[test]
    fn an_unchanged_tree_is_not_laid_out_again() {
        // A parent and two children, laid out; then the same styles and the same children again, as every
        // frame gives them: nothing is marked to be laid out again. A changed style still is.
        let mut ctx = UiContext::new();
        let (root, a, b) = (Entity::new(1, 0), Entity::new(2, 0), Entity::new(3, 0));
        let boxed = Style {
            width: crate::components::Val::Px(40.0),
            height: crate::components::Val::Px(20.0),
            ..Default::default()
        };
        for e in [root, a, b] {
            ctx.sync_style(e, &boxed);
        }
        ctx.set_children(root, &[a, b]);
        ctx.compute_root_layout(root);
        let node = |ctx: &UiContext, e: Entity| ctx.entity_to_node[&e];
        assert!(!ctx.taffy.dirty(node(&ctx, root)).unwrap(), "laid out");
        for e in [root, a, b] {
            ctx.sync_style(e, &boxed);
        }
        ctx.set_children(root, &[a, b]);
        assert!(
            !ctx.taffy.dirty(node(&ctx, root)).unwrap(),
            "the same tree again: nothing to lay out"
        );
        ctx.sync_style(
            a,
            &Style {
                width: crate::components::Val::Px(60.0),
                ..boxed
            },
        );
        assert!(
            ctx.taffy.dirty(node(&ctx, root)).unwrap(),
            "a changed style is laid out again"
        );
    }

    /// Node lifecycle at the `UiContext` level: styles create nodes, dropping an
    /// entity from the keep-set frees both the mapping and the taffy node.
    #[test]
    fn retain_entities_frees_dropped_nodes() {
        let mut ctx = UiContext::new();
        ctx.sync_style(Entity::new(7, 0), &Style::default());
        ctx.sync_style(Entity::new(8, 0), &Style::default());
        assert!(ctx.is_tracked(Entity::new(7, 0)) && ctx.is_tracked(Entity::new(8, 0)));
        assert_eq!(ctx.tracked_count(), 2);
        assert_eq!(ctx.node_count(), 2);

        let keep: HashSet<Entity> = [Entity::new(7, 0)].into_iter().collect();
        ctx.retain_entities(&keep);
        assert!(ctx.is_tracked(Entity::new(7, 0)));
        assert!(!ctx.is_tracked(Entity::new(8, 0)));
        assert_eq!(ctx.tracked_count(), 1);
        assert_eq!(
            ctx.node_count(),
            1,
            "the dropped entity's taffy node must be freed"
        );
    }
}
