//! The world-reading half of text, shared by both draw paths — and the bridge from `gizmo-ui`.
//!
//! # Why it is in the facade
//!
//! The same reason as [`super::decals::collect_decals`]: it needs both halves and they live in
//! different crates. [`TextRenderer`](gizmo_renderer::text::TextRenderer) and
//! [`Text`](gizmo_renderer::components::Text) are in `gizmo-renderer`, and `GlobalTransform` —
//! which is where a world label *is* — is in `gizmo-physics-core`, which the renderer does not
//! depend on. This is the lowest crate that can see both.
//!
//! `gizmo-ui` makes that sharper rather than looser. It sits **above** `gizmo-app`, so the renderer
//! cannot see a `Node` and never will; the facade is the only place that sees a laid-out UI box and
//! a glyph atlas at once. So the bridge is here, and it is small: `Node` publishes absolute
//! window-pixel rects and `TextSpace::Screen` takes absolute window pixels, so connecting them is
//! an anchor and a colour rather than a layout engine.
//!
//! Being `pub` is the point. `gizmo-studio` calls this rather than keeping a second copy, so the
//! two paths cannot drift about where a label sits — which is exactly the divergence
//! `gizmo-studio/tests/render_parity.rs` exists to catch, and exactly what happened to decals
//! before that test was written.

use gizmo_core::Entity;
use gizmo_math::{Vec2, Vec3, Vec4};

use crate::core::World;
use crate::renderer::components::Text;
use crate::renderer::Renderer;

/// What a UI node's label measures, for layout ([`ContentSize`](crate::ui::ContentSize)): laid out
/// with `fonts` as the draw lays it out — its face, size, spans, columns and `max_width` (a label
/// on a box wraps there and nowhere else) — in the layout pixels its `size_px` is in; the draw
/// scales both by the same `UiScale`. A world label is not on a box and measures nothing.
///
/// [`publish_render_stats`](super::publish_render_stats) installs one over the renderer's faces;
/// a test without a renderer installs one over a library of its own.
#[cfg(feature = "ui")]
#[must_use]
pub fn text_content_measure(
    fonts: std::sync::Arc<crate::renderer::text::FontLibrary>,
) -> crate::ui::ContentMeasure {
    let known = std::sync::Mutex::new(MeasuredTexts::default());
    crate::ui::ContentMeasure(std::sync::Arc::new(move |world: &World, e: Entity| {
        let texts = world.query::<&Text>();
        let t = texts.get(e)?;
        if matches!(
            t.space,
            crate::renderer::components::TextSpace::World { .. }
        ) {
            return None;
        }
        // (a lock someone panicked in holds sizes that are right all the same)
        let mut known = known
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((was, size)) = known.of.get(&e) {
            if was == t {
                return Some(*size);
            }
        }
        let laid = fonts.layout_text(t, t.max_width)?;
        let size = Vec2::new(laid.width, laid.height);
        known.take_in(world, e, t, size);
        Some(size)
    }))
}

/// The labels measured so far, each as it was then, and how large that is: every one is asked about in every
/// frame, and laying a thousand out again to find that none changed took 3 ms of it.
#[cfg(feature = "ui")]
#[derive(Default)]
struct MeasuredTexts {
    of: std::collections::HashMap<Entity, (Text, Vec2)>,
    /// At how many those of entities that are gone are let go.
    full: usize,
}

#[cfg(feature = "ui")]
impl MeasuredTexts {
    fn take_in(&mut self, world: &World, entity: Entity, text: &Text, size: Vec2) {
        if self.of.len() >= self.full.max(256) {
            self.of.retain(|&e, _| world.is_alive(e));
            self.full = 2 * self.of.len();
        }
        self.of.insert(entity, (text.clone(), size));
    }
}

/// The faces the installed [`text_content_measure`] lays out with, to see when the renderer's change.
#[cfg(feature = "ui")]
struct MeasuredFonts(std::sync::Arc<crate::renderer::text::FontLibrary>);

/// Installs [`text_content_measure`] over the renderer's faces in the game world, and again whenever
/// they change (a face loaded later). Before the first frame's draw there is none, so that frame's
/// labels lay out at no size; every frame after measures them.
#[cfg(feature = "ui")]
pub(crate) fn publish_text_measure(world: &mut World, renderer: &Renderer) {
    let Some(text) = renderer.text.as_ref() else {
        return;
    };
    let fonts = text.shared_library();
    if world
        .get_resource::<MeasuredFonts>()
        .is_some_and(|m| std::sync::Arc::ptr_eq(&m.0, &fonts))
    {
        return;
    }
    world.insert_resource(text_content_measure(fonts.clone()));
    world.insert_resource(text_caret_hit(fonts.clone()));
    world.insert_resource(text_field_metrics(fonts.clone()));
    world.insert_resource(MeasuredFonts(fonts));
}

/// A text field as the draw lays it out: its shown text (dots for a password) at the UI's scale, wrapping
/// narrower by its scrollbar while that shows; where that text is anchored with nothing scrolled; and what of
/// it shows — the content box for one line, the padding box less the scrollbar for a textarea.
#[cfg(feature = "ui")]
pub(crate) struct FieldView {
    pub item: Text,
    pub anchor: Vec2,
    pub view: [Vec2; 2],
    pub content: Vec2,
    pub bar: bool,
}

/// [`FieldView`] of field `e`: `bar` says whether its scrollbar shows (`None`: decide — it shows when the
/// text, laid out full width, is taller than the content box).
#[cfg(feature = "ui")]
pub(crate) fn field_view(
    world: &World,
    fonts: &crate::renderer::text::FontLibrary,
    e: Entity,
    k: f32,
    bar: Option<bool>,
) -> Option<FieldView> {
    let texts = world.query::<&Text>();
    let t = texts.get(e)?;
    let fields = world.query::<&crate::ui::TextInput>();
    let f = fields.get(e)?;
    let nodes = world.query::<&crate::ui::Node>();
    let n = nodes.get(e)?;
    let mut item = if k == 1.0 {
        t.clone()
    } else {
        scale_text(t, k)
    };
    item.content = f.display().unwrap_or_default();
    let (position, size) = (n.content_position(), n.content_size());
    let anchor = position + size * item.anchor.factors();
    let width = f
        .scrollbar
        .filter(|_| f.multiline)
        .map_or(0.0, |b| b.width * k);
    let bar = width > 0.0
        && bar.unwrap_or_else(|| {
            fonts
                .layout_text(&item, item.max_width)
                .is_some_and(|l| l.height > size.y + 0.5)
        });
    if bar {
        item.max_width = item.max_width.map(|w| (w - width).max(1.0));
    }
    let view = if f.multiline {
        let lo = n.position + Vec2::new(n.border.x, n.border.y);
        let hi =
            n.position + n.size - Vec2::new(n.border.z + if bar { width } else { 0.0 }, n.border.w);
        [lo, hi]
    } else {
        [position, position + size]
    };
    Some(FieldView {
        item,
        anchor,
        view,
        content: size,
        bar,
    })
}

/// The UI scale a field's text is drawn at.
#[cfg(feature = "ui")]
fn field_scale(world: &World, e: Entity) -> f32 {
    text_scale(world, true, false).unwrap_or(1.0) * TextLookups::new(world).node_scale(e)
}

/// The [`FieldMetrics`](crate::ui::FieldMetrics) for a text field drawn by this module: its caret, view and
/// text size as [`field_view`] lays it out with `fonts`.
#[cfg(feature = "ui")]
#[must_use]
pub fn text_field_metrics(
    fonts: std::sync::Arc<crate::renderer::text::FontLibrary>,
) -> crate::ui::FieldMetrics {
    crate::ui::FieldMetrics(std::sync::Arc::new(move |world: &World, e: Entity| {
        let v = field_view(world, &fonts, e, field_scale(world, e), None)?;
        let fields = world.query::<&crate::ui::TextInput>();
        let f = fields.get(e)?;
        let screen = world
            .get_resource::<crate::core::window::WindowInfo>()
            .map_or(Vec2::ONE, |w| Vec2::new(w.width, w.height));
        let c = f.display_byte(f.caret());
        let caret =
            crate::renderer::text::text_range_rects(&fonts, &v.item, Some(v.anchor), screen, c, c)
                .into_iter()
                .next()?;
        let laid = fonts.layout_text(&v.item, v.item.max_width)?;
        let size = Vec2::new(laid.width, laid.height);
        Some(
            crate::ui::FieldLayout::new(caret, v.view, size, v.content, v.bar)
                .at(v.anchor - v.item.anchor.factors() * size),
        )
    }))
}

/// The [`CaretHit`](crate::ui::CaretHit) for a text field drawn by this module: its text laid out with
/// `fonts` where the draw places it ([`field_view`], scrolled) and the character boundary nearest the pointer.
#[cfg(feature = "ui")]
#[must_use]
pub fn text_caret_hit(
    fonts: std::sync::Arc<crate::renderer::text::FontLibrary>,
) -> crate::ui::CaretHit {
    crate::ui::CaretHit(std::sync::Arc::new(
        move |world: &World, e: Entity, (x, y): (f32, f32)| {
            let fields = world.query::<&crate::ui::TextInput>();
            let f = fields.get(e)?;
            let v = field_view(world, &fonts, e, field_scale(world, e), Some(f.bar_shown()))?;
            let screen = world
                .get_resource::<crate::core::window::WindowInfo>()
                .map_or(Vec2::ONE, |w| Vec2::new(w.width, w.height));
            let bounds: Vec<usize> = (0..=f.value.chars().count())
                .map(|i| f.display_byte(i))
                .collect();
            crate::renderer::text::text_caret_at(
                &fonts,
                &v.item,
                Some(v.anchor - f.scroll()),
                screen,
                Vec2::new(x, y),
                &bounds,
            )
        },
    ))
}

/// One laid-out UI box: `(entity, top-left, size, background, corner radius)` — the radius only for a
/// part drawn on a node's box (a classic scrollbar's thumb); the node's own box is rounded by its style.
///
/// Deliberately carries no `gizmo-ui` type. Everything past [`ui_boxes`] is the same code whether
/// the `ui` feature is on or off, which is what keeps the feature from forking the draw loop.
type UiBox = (Entity, Vec2, Vec2, Option<Vec4>, f32);

/// Every entity `gizmo-ui` has laid out this frame — and, right after a [`Slider`](crate::ui::Slider)'s
/// own box, a second box for its fill: from the left edge to `value` of the width. Same entity, so
/// same layer and clip; queued after the background, so over it; and a background, so under every
/// label of the layer.
///
/// Empty without the feature — and empty is the honest answer rather than a `cfg` around the loop
/// below: a build with no UI crate has no UI boxes, which is the same thing a build with an empty
/// UI tree has.
#[cfg(feature = "ui")]
fn ui_boxes(world: &World) -> Vec<UiBox> {
    let nodes = world.query::<&crate::ui::Node>();
    let backgrounds = world.query::<&crate::ui::BackgroundColor>();
    let sliders = world.query::<&crate::ui::Slider>();
    let sticks = world.query::<&crate::ui::VirtualStick>();
    let bars = world.query::<&crate::ui::ProgressBar>();
    let toggles = world.query::<&crate::ui::Toggle>();
    let scrolls = world.query::<&crate::ui::Scroll>();
    // Built once for the whole tree: per node it was ten queries, each a walk of every archetype.
    let lookups = TextLookups::new(world);
    let mut out = Vec::new();
    for id in tree_order(world) {
        let Some(node) = nodes.get(id) else { continue };
        if !node.visible {
            continue;
        }
        let start = out.len();
        out.push((
            id,
            node.position,
            node.size,
            backgrounds.get(id).map(|c| c.0),
            0.0,
        ));
        if let Some(s) = sliders.get(id) {
            let w = node.size.x * s.value.clamp(0.0, 1.0);
            out.push((
                id,
                node.position,
                Vec2::new(w, node.size.y),
                Some(s.fill),
                0.0,
            ));
        }
        // A scrolling list's thumb, while something overflows: a classic bar's in its own colour and
        // corners, the overlay's white, brighter while it is held.
        if let Some(s) = scrolls.get(id) {
            if let Some((at, size)) = s.thumb(node) {
                match s.bar.filter(|_| s.bar_shown()) {
                    Some(b) => out.push((
                        id,
                        at,
                        size,
                        Some(b.thumb),
                        (b.radius * size.x / b.width.max(f32::EPSILON)).min(size.x * 0.5),
                    )),
                    None => {
                        let alpha = if s.is_dragging_thumb() { 0.7 } else { 0.4 };
                        out.push((id, at, size, Some(Vec4::new(1.0, 1.0, 1.0, alpha)), 0.0));
                    }
                }
            }
        }
        if let Some(b) = bars.get(id) {
            let w = node.size.x * b.value.clamp(0.0, 1.0);
            out.push((
                id,
                node.position,
                Vec2::new(w, node.size.y),
                Some(b.fill),
                0.0,
            ));
        }
        // A toggle's check box at the left edge: a frame, and a filled square inside while on.
        if let Some(t) = toggles.get(id) {
            let side = node.size.y * 0.5;
            let at = node.position + Vec2::new(node.size.y * 0.25, node.size.y * 0.25);
            out.push((
                id,
                at,
                Vec2::splat(side),
                Some(Vec4::new(1.0, 1.0, 1.0, 0.35)),
                0.0,
            ));
            if t.on {
                let inner = side * 0.6;
                out.push((
                    id,
                    at + Vec2::splat((side - inner) * 0.5),
                    Vec2::splat(inner),
                    Some(Vec4::new(0.35, 0.75, 1.0, 1.0)),
                    0.0,
                ));
            }
        }
        // A stick's knob: at rest in the middle of its box; held, where the finger came down plus
        // the push (screen `y` is down, the stick's is up).
        if let Some(s) = sticks.get(id) {
            let side = node.size.x.min(node.size.y) * 0.35;
            let rest = if s.is_held() {
                s.centre()
            } else {
                node.position + node.size * 0.5
            };
            let at =
                rest + Vec2::new(s.value().x, -s.value().y) * s.radius * display_density(world);
            out.push((
                id,
                at - Vec2::splat(side * 0.5),
                Vec2::splat(side),
                Some(s.knob),
                0.0,
            ));
        }
        // A fading box fades all of its parts.
        let alpha = lookups.opacity(id);
        if alpha < 1.0 {
            for b in &mut out[start..] {
                if let Some(c) = b.3.as_mut() {
                    c.w *= alpha;
                }
            }
        }
    }
    out
}

/// A UI node's box beyond a flat fill: its border colour and width, corner radius, gradient and
/// shadow (colour, offset, blur, spread).
struct BoxStyle {
    border: Option<Vec4>,
    /// Left, top, right, bottom.
    border_width: Vec4,
    /// Top left, top right, bottom right, bottom left.
    radius: Vec4,
    /// From, to, and which way it runs.
    gradient: Option<(Vec4, Vec4, crate::renderer::text::GradientAxis)>,
    shadow: Option<(Vec4, Vec2, f32, f32)>,
    /// The outline (`Outline`): colour, width, offset, in window pixels.
    outline: Option<(Vec4, f32, f32)>,
    /// The border is dashed (`BorderStyle::Dashed`).
    dashed: bool,
    /// How much of the border's turn is drawn (`BorderArc`; 1: all of it).
    arc: f32,
    /// The backdrop blur's deviation, in window pixels (0: none).
    backdrop: f32,
    /// The node's own `BackgroundColor`, unfaded: a frosted box fades as a whole, its colours apart from
    /// its opacity (the box list's colours are already faded).
    fill: Option<Vec4>,
}

/// Every node that styles its box ([`BorderColor`](crate::ui::BorderColor),
/// [`BorderRadius`](crate::ui::BorderRadius), [`BackgroundGradient`](crate::ui::BackgroundGradient),
/// [`BoxShadow`](crate::ui::BoxShadow)); `None` when none does.
#[cfg(feature = "ui")]
fn ui_box_styles(world: &World) -> Option<std::collections::HashMap<Entity, BoxStyle>> {
    let borders = world.query::<(Entity, &crate::ui::BorderColor)>();
    let radii = world.query::<(Entity, &crate::ui::BorderRadius)>();
    let gradients = world.query::<(Entity, &crate::ui::BackgroundGradient)>();
    let shadows = world.query::<(Entity, &crate::ui::BoxShadow)>();
    let backdrops = world.query::<(Entity, &crate::ui::BackdropBlur)>();
    let outlines = world.query::<(Entity, &crate::ui::Outline)>();
    let styles = world.query::<(Entity, &crate::ui::BorderStyle)>();
    let arcs = world.query::<(Entity, &crate::ui::BorderArc)>();
    let nodes = world.query::<&crate::ui::Node>();
    let mut out: std::collections::HashMap<Entity, BoxStyle> = std::collections::HashMap::new();
    let fills = world.query::<&crate::ui::BackgroundColor>();
    let new = |e: Entity| BoxStyle {
        border: None,
        border_width: nodes.get(e).map_or(Vec4::ZERO, |n| n.border),
        radius: Vec4::ZERO,
        gradient: None,
        shadow: None,
        outline: None,
        dashed: false,
        arc: 1.0,
        backdrop: 0.0,
        fill: fills.get(e).map(|c| c.0),
    };
    // (a UI pixel is this many window pixels, times what the node is scaled by: `UiTransform::scale`)
    let ui = ui_text_scale(world).unwrap_or(1.0);
    let scale = |e: Entity| ui * nodes.get(e).map_or(1.0, |n| n.scale);
    for (e, b) in backdrops.iter() {
        if b.0 > 0.0 {
            out.entry(e).or_insert_with(|| new(e)).backdrop = b.0 * scale(e);
        }
    }
    for (e, b) in borders.iter() {
        out.entry(e).or_insert_with(|| new(e)).border = Some(b.0);
    }
    for (e, r) in radii.iter() {
        out.entry(e).or_insert_with(|| new(e)).radius = r.to_vec4() * scale(e);
    }
    for (e, g) in gradients.iter() {
        use crate::renderer::text::GradientAxis;
        let axis = match (g.radial, g.angle) {
            (Some(at), _) => GradientAxis::Radial(at),
            (None, Some(deg)) => GradientAxis::Angle(deg),
            (None, None) if g.horizontal => GradientAxis::Horizontal,
            (None, None) => GradientAxis::Vertical,
        };
        out.entry(e).or_insert_with(|| new(e)).gradient = Some((g.from, g.to, axis));
    }
    for (e, s) in shadows.iter() {
        let k = scale(e);
        out.entry(e).or_insert_with(|| new(e)).shadow =
            Some((s.color, s.offset * k, s.blur * k, s.spread * k));
    }
    for (e, b) in styles.iter() {
        if *b == crate::ui::BorderStyle::Dashed {
            out.entry(e).or_insert_with(|| new(e)).dashed = true;
        }
    }
    for (e, a) in arcs.iter() {
        out.entry(e).or_insert_with(|| new(e)).arc = a.0;
    }
    for (e, o) in outlines.iter() {
        if o.width > 0.0 {
            let k = scale(e);
            out.entry(e).or_insert_with(|| new(e)).outline =
                Some((o.color, o.width * k, o.offset * k));
        }
    }
    (!out.is_empty()).then_some(out)
}

#[cfg(not(feature = "ui"))]
fn ui_box_styles(_world: &World) -> Option<std::collections::HashMap<Entity, BoxStyle>> {
    None
}

/// Every UI node in painting order: a parent before its children, earlier siblings (in
/// `Children` order) before later ones and everything under them — depth first, as a page is
/// painted. The renderer keeps the queue order within a layer, so this is what puts an item over
/// the slot it sits in.
///
/// It used to be the node storage's own order, which is by *archetype*: a slot (`NodeBundle` +
/// a drop target) and the item inside it (`ButtonBundle` + a drag) live in different tables, and
/// whichever table came first was painted first — in `birlestir`, every slot over its own item.
#[cfg(feature = "ui")]
fn tree_order(world: &World) -> Vec<Entity> {
    let nodes = world.query::<&crate::ui::Node>();
    let parents = world.query::<&crate::core::component::Parent>();
    let children = world.query::<&crate::core::component::Children>();
    let parent_node = |id: Entity| {
        parents
            .get(id)
            .filter(|p| world.is_alive(p.0))
            .map(|p| p.0)
            .filter(|p| nodes.get(*p).is_some())
    };
    // A node whose parent is not a node starts a tree of its own; the trees are painted in the
    // order their roots were spawned ([`UiRoots`]), any the game world's order does not hold yet
    // after them.
    let roots = match world.get_resource::<UiRoots>() {
        Some(ordered) => {
            let now: std::collections::BTreeSet<Entity> = ui_roots(world).into_iter().collect();
            let mut roots: Vec<Entity> = ordered
                .0
                .iter()
                .copied()
                .filter(|e| now.contains(e))
                .collect();
            let known: std::collections::HashSet<Entity> = roots.iter().copied().collect();
            roots.extend(now.into_iter().filter(|e| !known.contains(e)));
            roots
        }
        None => roots_by_birth(world),
    };
    let total = world.query::<(Entity, &crate::ui::Node)>().iter().count();
    let mut order = Vec::with_capacity(total);
    let mut stack: Vec<Entity> = roots.into_iter().rev().collect();
    // Bounded: a `Children` list written by hand can name a node twice or form a loop.
    while let Some(id) = stack.pop() {
        if order.len() >= total {
            break;
        }
        order.push(id);
        if let Some(c) = children.get(id) {
            stack.extend(
                c.0.iter()
                    .rev()
                    .filter(|k| world.is_alive(**k))
                    .copied()
                    .filter(|&k| parent_node(k) == Some(id)),
            );
        }
    }
    order
}

/// The UI's trees in the order their roots were spawned: what [`tree_order`] paints them in. Worked
/// out on the game world by [`order_ui_roots`], from its allocator, for a draw that may run on a
/// copy of it ([`RenderWorld`](super::RenderWorld)), whose allocator handed the same ids out in the
/// order it copied them.
#[cfg(feature = "ui")]
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UiRoots(pub Vec<Entity>);

/// Writes [`UiRoots`] (only when it changed, so a copy clones it only then). Spawned earlier,
/// painted earlier — by the allocator's birth numbers, not by the ids: a recycled id is an old,
/// small one, and an `Entity` orders by its generation first, so a screen spawned after another
/// was taken off painted its first nodes (the recycled ids) over its later ones (until 2026-12-09:
/// a game's panel over its own buttons).
#[cfg(feature = "ui")]
pub fn order_ui_roots(world: &mut World) {
    let roots = roots_by_birth(world);
    if world.get_resource::<UiRoots>().is_none_or(|r| r.0 != roots) {
        world.insert_resource(UiRoots(roots));
    }
}

/// The UI's root nodes — a node whose parent is not a node — by their birth numbers.
#[cfg(feature = "ui")]
fn roots_by_birth(world: &World) -> Vec<Entity> {
    let entities = world.get_resource::<crate::core::entity::allocator::Entities>();
    let state = entities
        .as_ref()
        .map(|e| e.state.lock().unwrap_or_else(|p| p.into_inner()));
    let birth = |e: Entity| {
        state
            .as_ref()
            .and_then(|s| s.births.get(e.id() as usize).copied())
            .unwrap_or(u64::MAX)
    };
    let mut roots: Vec<(u64, Entity)> =
        ui_roots(world).into_iter().map(|e| (birth(e), e)).collect();
    roots.sort_unstable();
    roots.into_iter().map(|(_, e)| e).collect()
}

/// Every UI node whose parent is not a node, in no order.
#[cfg(feature = "ui")]
fn ui_roots(world: &World) -> Vec<Entity> {
    let nodes = world.query::<&crate::ui::Node>();
    let parents = world.query::<&crate::core::component::Parent>();
    let is_root = |id: Entity| {
        parents
            .get(id)
            .filter(|p| world.is_alive(p.0))
            .is_none_or(|p| nodes.get(p.0).is_none())
    };
    world
        .query::<(Entity, &crate::ui::Node)>()
        .iter()
        .map(|(entity, _)| entity)
        .filter(|&id| is_root(id))
        .collect()
}

/// The [`UiScale`](crate::ui::UiScale) factor for labels on UI boxes, or `None` when it is `1`
/// (no resource, or a factor of one) — the common case, which then clones nothing.
#[cfg(feature = "ui")]
fn ui_text_scale(world: &World) -> Option<f32> {
    let density = display_density(world);
    let k = world
        .get_resource::<crate::ui::UiScale>()
        .map_or(density, |s| s.on_display(density));
    (k != 1.0).then_some(k)
}

#[cfg(not(feature = "ui"))]
fn ui_text_scale(_world: &World) -> Option<f32> {
    None
}

/// Frame pixels per logical pixel (`DisplayScale`, 1 without one).
fn display_density(world: &World) -> f32 {
    world
        .get_resource::<crate::core::window::DisplayScale>()
        .map_or(1.0, |d| d.get())
}

/// What a text's font is multiplied by: a label on a UI box grows with the layout, a HUD line with
/// the display, and a label with its `own_size` — one in the world, which has its `px_per_unit`, or one
/// in frame pixels (`Text::frame_pixels`) — with neither.
fn text_scale(world: &World, on_a_box: bool, own_size: bool) -> Option<f32> {
    if on_a_box {
        ui_text_scale(world)
    } else if own_size {
        None
    } else {
        Some(display_density(world)).filter(|&k| k != 1.0)
    }
}

/// `item` at `k` times its size: the font, and the width it wraps at.
fn scale_text(item: &Text, k: f32) -> Text {
    let mut t = item.clone();
    t.size_px *= k;
    t.max_width = t.max_width.map(|w| w * k);
    t.space = t.space.with_scaled_margin(k);
    t.letter_spacing *= k;
    t.line_height = t.line_height.map(|l| l * k);
    for s in &mut t.shadows {
        s.offset *= k;
        s.blur *= k;
    }
    // A span's own size and its inline box scale with the rest: until 2026-11-29 they did not, and a
    // label made of sized spans (a note with a bold run and a `<kbd>` box) drew at full size inside a
    // UI scaled to a third — three times too big, over everything below it.
    for s in &mut t.spans {
        s.size_px = s.size_px.map(|p| p * k);
        if let Some(b) = s.boxed.as_mut() {
            b.border_width *= k;
            b.radius *= k;
            b.pad *= k;
            b.margin *= k;
        }
    }
    t
}

#[cfg(not(feature = "ui"))]
fn ui_boxes(_world: &World) -> Vec<UiBox> {
    Vec::new()
}

/// The box a `Text` on a laid-out UI node is placed in: the node's inside its padding and border
/// (`Node::content_position`, `content_size`), top-left and size. `None` for an entity with no node.
#[cfg(feature = "ui")]
fn ui_text_box(world: &World, id: Entity) -> Option<(Vec2, Vec2)> {
    world
        .query::<&crate::ui::Node>()
        .get(id)
        .map(|n| (n.content_position(), n.content_size()))
}

#[cfg(not(feature = "ui"))]
fn ui_text_box(_world: &World, _id: Entity) -> Option<(Vec2, Vec2)> {
    None
}

/// A `Text` shown a character at a time — dialogue, a tutorial line, a typed-out intro. Put it
/// beside a `Text`: the label draws the first [`visible`](Self::visible) characters of what it
/// would otherwise show (its content, a `LocalizedText`'s string, a field's value), and a new
/// string starts typing from the beginning.
///
/// Advanced by both draw paths on the animation clock, so a paused game pauses it.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Typewriter {
    /// How fast it types.
    pub chars_per_second: f32,
    shown: f32,
    total: usize,
    seen: u64,
    finished: bool,
    just_finished: bool,
}

impl Typewriter {
    /// Typing `chars_per_second` characters a second, from the beginning.
    #[must_use]
    pub fn new(chars_per_second: f32) -> Self {
        Self {
            chars_per_second,
            shown: 0.0,
            total: 0,
            seen: 0,
            finished: false,
            just_finished: false,
        }
    }

    /// How many characters it shows now.
    #[must_use]
    pub fn visible(&self) -> usize {
        if self.finished {
            self.total
        } else {
            (self.shown as usize).min(self.total)
        }
    }

    /// Shows the rest at once — the "press to skip" of every dialogue box.
    pub fn skip(&mut self) {
        self.shown = self.total as f32;
    }

    /// Types the same string again from the start.
    pub fn restart(&mut self) {
        self.shown = 0.0;
        self.finished = false;
    }

    /// Everything is shown.
    #[must_use]
    pub fn is_finished(&self) -> bool {
        self.finished
    }

    /// It finished this frame — typed its last character, or was skipped.
    #[must_use]
    pub fn just_finished(&self) -> bool {
        self.just_finished
    }

    /// One frame: `text` is what the label would show, `dt` the animation step.
    fn step(&mut self, text: &str, dt: f32) {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        text.hash(&mut h);
        let seen = h.finish();
        if seen != self.seen {
            // A new line of dialogue: from the top.
            self.seen = seen;
            self.total = text.chars().count();
            self.restart();
        }
        self.just_finished = false;
        if self.finished {
            return;
        }
        if dt > 0.0 && self.chars_per_second > 0.0 {
            self.shown += self.chars_per_second * dt;
        }
        if self.shown >= self.total as f32 {
            self.finished = true;
            self.just_finished = true;
        }
    }
}

gizmo_core::impl_component!(Typewriter);

/// Advances every [`Typewriter`] by `dt` against what its label would show. Both draw paths call
/// it, on the animation clock.
pub fn typewriter_system(world: &mut World, dt: f32) {
    let lines: Vec<(Entity, String)> = {
        let texts = world.query::<&Text>();
        let lookups = TextLookups::new(world);
        world
            .query::<(Entity, &Typewriter)>()
            .iter()
            .filter_map(|(entity, _)| {
                let t = texts.get(entity)?;
                let s = lookups.shown(entity).unwrap_or_else(|| t.content.clone());
                Some((entity, s))
            })
            .collect()
    };
    let mut typers = world.query_mut::<&mut Typewriter>();
    for (id, line) in lines {
        if let Some(mut t) = typers.get_mut(id) {
            let mut next = *t;
            next.step(&line, dt);
            if next != *t {
                *t = next;
            }
        }
    }
}

/// The string a [`LocalizedText`](crate::app::locale::LocalizedText) shows this frame, in the
/// game's [`Locale`](crate::app::locale::Locale) — written by [`resolve_localized_texts`] in the
/// frame's preparation, and what the draw reads.
///
/// The draw used to resolve labels itself, which made it a writer: a lookup that misses records
/// the key in the locale (`Locale::missing`, behind a lock, from a shared borrow). Drawn from a
/// copy of the world, those keys would have gone into the copy's locale and never reached the game.
/// Resolved in the preparation they are recorded where the game reads them, and the draw needs no
/// `Locale` at all. Written only when the string changes, so a copy of the world takes it again on
/// those frames and no others.
#[derive(Clone, Debug, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct LocalizedLabel(pub String);

gizmo_core::impl_component!(LocalizedLabel);

/// Resolves every [`LocalizedText`](crate::app::locale::LocalizedText) against the world's
/// [`Locale`](crate::app::locale::Locale) into its [`LocalizedLabel`]: written where the string
/// changed, removed where the label or the locale is gone (the `Text` then shows as authored).
/// The frame's clocks run it first ([`advance_frame_clocks`](super::advance_frame_clocks)) — a
/// typewriter types what the label resolves to — and the editor's pipeline runs it too.
pub fn resolve_localized_texts(world: &mut World) {
    use crate::app::locale::{Locale, LocalizedText};
    use crate::core::query::Without;
    let mut written = Vec::new();
    let mut gone = Vec::new();
    {
        let locale = world.get_resource::<Locale>();
        let shown = world.query::<&LocalizedLabel>();
        for (entity, text) in world.query::<(Entity, &LocalizedText)>().iter() {
            match locale.as_deref() {
                Some(locale) => {
                    let line = text.resolve(locale);
                    if shown.get(entity).is_none_or(|l| l.0 != line) {
                        written.push((entity, line));
                    }
                }
                None if shown.get(entity).is_some() => gone.push(entity),
                None => {}
            }
        }
        gone.extend(
            world
                .query_filtered::<(Entity, &LocalizedLabel), Without<LocalizedText>>()
                .iter()
                .map(|(entity, _)| entity),
        );
    }
    for (entity, line) in written {
        world.add_component(entity, LocalizedLabel(line));
    }
    for entity in gone {
        world.remove_component::<LocalizedLabel>(entity);
    }
}

/// Every open dropdown's rows: `(entity, [(top-left, size, colour, label)])`.
#[cfg(feature = "ui")]
fn dropdown_lists(world: &World) -> Vec<(Entity, Vec<(Vec2, Vec2, Vec4, String)>)> {
    let nodes = world.query::<&crate::ui::Node>();
    world
        .query::<(Entity, &crate::ui::Dropdown)>()
        .iter()
        .filter(|(_, d)| d.is_open())
        .filter_map(|(entity, d)| {
            let node = nodes.get(entity).filter(|n| n.visible)?;
            let rows = d
                .options
                .iter()
                .enumerate()
                .map(|(i, label)| {
                    let (at, size) = d.option_rect(node, i);
                    let colour = if d.hovered() == Some(i) {
                        Vec4::new(0.32, 0.38, 0.5, 0.98)
                    } else if i == d.selected {
                        Vec4::new(0.2, 0.32, 0.52, 0.98)
                    } else {
                        Vec4::new(0.12, 0.13, 0.17, 0.98)
                    };
                    (at, size, colour, label.clone())
                })
                .collect();
            Some((entity, rows))
        })
        .collect()
}

/// Every tooltip that is up: its element, the pointer, what it says.
#[cfg(feature = "ui")]
fn tooltips(world: &World) -> Vec<(Entity, Vec2, String)> {
    world
        .query::<(Entity, &crate::ui::Tooltip)>()
        .iter()
        .filter_map(|(entity, t)| t.shown_at().map(|p| (entity, p, t.text.clone())))
        .collect()
}

#[cfg(not(feature = "ui"))]
fn tooltips(_world: &World) -> Vec<(Entity, Vec2, String)> {
    Vec::new()
}

/// Where a tooltip's box goes: below and right of the pointer (clear of the cursor's arrow), or
/// flipped to the other side of it where that would leave the window, and never off its top-left.
/// `text` is the laid-out text's size, `pad` the margin around it.
fn tooltip_box(pointer: Vec2, text: Vec2, pad: f32, screen: Vec2) -> (Vec2, Vec2) {
    let size = text + Vec2::splat(2.0 * pad);
    let mut at = pointer + Vec2::new(14.0, 20.0);
    if at.x + size.x > screen.x {
        at.x = pointer.x - 6.0 - size.x;
    }
    if at.y + size.y > screen.y {
        at.y = pointer.y - 6.0 - size.y;
    }
    (at.max(Vec2::ZERO), size)
}

#[cfg(not(feature = "ui"))]
fn dropdown_lists(_world: &World) -> Vec<(Entity, Vec<(Vec2, Vec2, Vec4, String)>)> {
    Vec::new()
}

/// Every lookup the text pass makes for each label, its queries built once for the pass.
///
/// The pass asked a dozen questions of every `Text` — hidden? clipped? on which layer? a field, a
/// dropdown, a translation, a typewriter? faded? — and each helper built its own query to ask,
/// and building a query walks every archetype of the world. In `dunya` (58 labels, 130 archetypes)
/// that was 3.4 ms a view, twice a frame with its minimap (measured 2026-11-16). The answers are
/// the same; the queries are built once.
pub(super) struct TextLookups<'w> {
    #[cfg(feature = "ui")]
    world: &'w World,
    #[cfg(feature = "ui")]
    parents: gizmo_core::query::Query<'w, &'w crate::core::component::Parent>,
    labels: gizmo_core::query::Query<'w, &'w LocalizedLabel>,
    typewriters: gizmo_core::query::Query<'w, &'w Typewriter>,
    #[cfg(feature = "ui")]
    ui: UiLookups<'w>,
}

#[cfg(feature = "ui")]
struct UiLookups<'w> {
    nodes: gizmo_core::query::Query<'w, &'w crate::ui::Node>,
    clips: gizmo_core::query::Query<'w, &'w crate::ui::ClipContent>,
    scrolls: gizmo_core::query::Query<'w, &'w crate::ui::Scroll>,
    transforms: gizmo_core::query::Query<'w, &'w crate::ui::UiTransform>,
    inputs: gizmo_core::query::Query<'w, &'w crate::ui::TextInput>,
    dropdowns: gizmo_core::query::Query<'w, &'w crate::ui::Dropdown>,
    layers: gizmo_core::query::Query<'w, &'w crate::ui::ZIndex>,
    radii: gizmo_core::query::Query<'w, &'w crate::ui::BorderRadius>,
    /// A UI pixel in window pixels (`ui_text_scale`), for a clipper's corner radii.
    scale: f32,
}

impl<'w> TextLookups<'w> {
    pub(super) fn new(world: &'w World) -> Self {
        Self {
            #[cfg(feature = "ui")]
            world,
            #[cfg(feature = "ui")]
            parents: world.query::<&crate::core::component::Parent>(),
            labels: world.query::<&LocalizedLabel>(),
            typewriters: world.query::<&Typewriter>(),
            #[cfg(feature = "ui")]
            ui: UiLookups {
                nodes: world.query::<&crate::ui::Node>(),
                clips: world.query::<&crate::ui::ClipContent>(),
                scrolls: world.query::<&crate::ui::Scroll>(),
                transforms: world.query::<&crate::ui::UiTransform>(),
                inputs: world.query::<&crate::ui::TextInput>(),
                dropdowns: world.query::<&crate::ui::Dropdown>(),
                layers: world.query::<&crate::ui::ZIndex>(),
                radii: world.query::<&crate::ui::BorderRadius>(),
                scale: ui_text_scale(world).unwrap_or(1.0),
            },
        }
    }

    #[cfg(feature = "ui")]
    fn parent(&self, id: Entity) -> Option<Entity> {
        self.parents
            .get(id)
            .filter(|p| self.world.is_alive(p.0))
            .map(|p| p.0)
    }

    fn hidden(&self, id: Entity) -> bool {
        #[cfg(feature = "ui")]
        return self.ui.nodes.get(id).is_some_and(|n| !n.visible);
        #[cfg(not(feature = "ui"))]
        {
            let _ = id;
            false
        }
    }

    fn clip(&self, entity: Entity) -> Option<[Vec2; 2]> {
        self.clip_shape(entity).map(|(r, _)| r)
    }

    /// What a node's own box (its background, border, shadow) is cut to: what its parent's content is — a node's
    /// `overflow: hidden` cuts what is inside it, never its own box.
    pub(super) fn box_clip_shape(&self, entity: Entity) -> Option<([Vec2; 2], Vec4)> {
        #[cfg(feature = "ui")]
        return self.parent(entity).and_then(|p| self.clip_shape(p));
        #[cfg(not(feature = "ui"))]
        {
            let _ = entity;
            None
        }
    }

    /// What `entity` is cut to: the boxes of the nodes above it (and it) that clip (`ClipContent`, a `Scroll`),
    /// intersected — each one's padding box, inside its border, as CSS's `overflow: hidden` cuts — and the corner
    /// radii of the nearest of them, its `BorderRadius` less its border (CSS's inner border radius; zero for a
    /// square one). `None` when nothing clips it.
    pub(super) fn clip_shape(&self, entity: Entity) -> Option<([Vec2; 2], Vec4)> {
        #[cfg(feature = "ui")]
        {
            let ui = &self.ui;
            let mut out: Option<[Vec2; 2]> = None;
            let mut radii: Option<Vec4> = None;
            let mut at = Some(entity);
            // Bounded: a hierarchy cycle (which the core prevents) must not hang a frame.
            for _ in 0..256 {
                let Some(id) = at else { break };
                if ui.clips.get(id).is_some() || ui.scrolls.get(id).is_some() {
                    if let Some(n) = ui.nodes.get(id) {
                        let b = n.border;
                        let r = [
                            n.position + Vec2::new(b.x, b.y),
                            n.position + n.size - Vec2::new(b.z, b.w),
                        ];
                        out = Some(match out {
                            Some([lo, hi]) => [lo.max(r[0]), hi.min(r[1])],
                            None => r,
                        });
                        if radii.is_none() {
                            let outer = ui
                                .radii
                                .get(id)
                                .map_or(Vec4::ZERO, |r| r.to_vec4() * ui.scale * n.scale);
                            // (each corner less the wider of the two borders it joins)
                            let inner = outer
                                - Vec4::new(b.x.max(b.y), b.z.max(b.y), b.z.max(b.w), b.x.max(b.w));
                            radii = Some(inner.max(Vec4::ZERO));
                        }
                    }
                }
                at = self.parent(id);
            }
            out.map(|r| (r, radii.unwrap_or(Vec4::ZERO)))
        }
        #[cfg(not(feature = "ui"))]
        {
            let _ = entity;
            None
        }
    }

    /// What a UI node is scaled by (`Node::scale`); 1 for none.
    pub(super) fn node_scale(&self, entity: Entity) -> f32 {
        #[cfg(feature = "ui")]
        return self.ui.nodes.get(entity).map_or(1.0, |n| n.scale);
        #[cfg(not(feature = "ui"))]
        {
            let _ = entity;
            1.0
        }
    }

    pub(super) fn opacity(&self, entity: Entity) -> f32 {
        #[cfg(feature = "ui")]
        {
            if self.ui.transforms.is_empty() {
                return 1.0;
            }
            let mut alpha = 1.0;
            let mut at = Some(entity);
            for _ in 0..256 {
                let Some(id) = at else { break };
                if let Some(t) = self.ui.transforms.get(id) {
                    alpha *= t.opacity.clamp(0.0, 1.0);
                }
                at = self.parent(id);
            }
            alpha
        }
        #[cfg(not(feature = "ui"))]
        {
            let _ = entity;
            1.0
        }
    }

    pub(super) fn layer(&self, entity: Entity) -> i32 {
        #[cfg(feature = "ui")]
        return crate::ui::layer_with(
            entity,
            |id| self.ui.layers.get(id).map(|z| z.0),
            |id| self.parent(id),
        );
        #[cfg(not(feature = "ui"))]
        {
            let _ = entity;
            0
        }
    }

    /// A focused text field's marks at `now` ([`TextCaretClock`](crate::ui::TextCaretClock)): its caret's byte
    /// offset in what it shows while the caret is on, and its selection's, in bytes.
    #[cfg(feature = "ui")]
    fn field_marks(&self, id: Entity, now: f64) -> Option<(Option<usize>, Option<(usize, usize)>)> {
        let f = self.ui.inputs.get(id).filter(|f| f.is_focused())?;
        let caret = f.caret_shown(now).then(|| f.display_byte(f.caret()));
        let sel = f
            .selection()
            .map(|r| (f.display_byte(r.start), f.display_byte(r.end)));
        Some((caret, sel))
    }

    /// What a field (its value, with a caret while focused), a dropdown (the selected option and a
    /// down-arrow) or a translation (its [`LocalizedLabel`]) shows on `id` instead of its `Text`.
    fn shown(&self, id: Entity) -> Option<String> {
        #[cfg(feature = "ui")]
        {
            if let Some(s) = self.ui.inputs.get(id).and_then(|f| f.display()) {
                return Some(s);
            }
            if let Some(d) = self.ui.dropdowns.get(id) {
                return Some(format!("{}  ▾", d.selected_option().unwrap_or("")));
            }
        }
        self.labels.get(id).map(|l| l.0.clone())
    }

    fn typed(&self, id: Entity, full: &str) -> Option<String> {
        let t = *self.typewriters.get(id)?;
        Some(full.chars().take(t.visible()).collect())
    }
}

/// A text field's selection behind its glyphs: Chrome's highlight in a focused window, measured
/// (rgb 1, 54, 161), the selected glyphs white on it.
#[cfg(feature = "ui")]
// (linear, as every UI colour here: sRGB 1, 54, 161)
const SELECTION_COLOR: Vec4 = Vec4::new(0.000_304, 0.036_889, 0.356_400, 1.0);

/// Whether a box's label, `k` times its size, is so far over or under what it is cut to that no line of
/// it can be seen: a long list's, scrolled away. Laying one out to cut every glyph of it costs as much as
/// drawing it. One whose lines are not known before it is laid out, or that reaches further than them,
/// is not told, and is cut as any other.
fn is_out_of_view(item: &Text, k: f32, anchor: Option<Vec2>, clip: Option<[Vec2; 2]>) -> bool {
    let (Some(at), Some([lo, hi])) = (anchor, clip) else {
        return false;
    };
    let plain = item.max_width.is_none()
        && !item.vertical
        && item.line_height.is_none()
        && item.spans.is_empty()
        && item.shadows.is_empty();
    // (twice the size is more than a line of any font there is here)
    let reach = 2.0 * item.size_px * k * item.content.lines().count().max(1) as f32;
    plain && (at.y + reach < lo.y || at.y - reach > hi.y)
}

/// Lays this frame's [`Text`] out, rasterises any glyph the atlas has not seen, and draws it —
/// with the UI backgrounds underneath.
///
/// Runs **after** TAA, into the HDR target and against the main depth buffer — the same slot the
/// debug gizmos use, and for the same reason: a temporal resolve smears an overlay that changes
/// every frame, and text is the most legible thing in a frame and so the most obviously smeared.
///
/// World labels are drawn here and depth-tested (a label behind a wall is behind the wall).
/// Screen text and UI backgrounds are only laid out and uploaded here: `Renderer::
/// run_post_processing` draws them onto the final image after tone mapping, so they are neither
/// exposed nor bloomed with the scene. A `Text` with no `GlobalTransform` still draws if it is screen-space — a
/// HUD element has no place in the world — and is skipped if it is not.
///
/// # What a `Node` on the same entity does
///
/// It **positions the text**: a screen-space `Text` beside a `gizmo-ui` [`Node`](crate::ui::Node)
/// is placed at the corner of the box's content — inside its padding and border, as its children
/// are — chosen by the text's anchor: `TopLeft` at the content's top-left, `Center` in the middle
/// of it. The position the component itself carries is ignored; a label set in from its box's
/// edge says so with the node's padding (on its very edge until 2026-11-24, whatever the padding). That is the only thing putting both on one entity can sensibly mean, and it is what
/// makes a laid-out button able to have a label. A `Node` does **not** clip the text and does not
/// resize it: a string longer than its box overflows it, because `gizmo-ui` has no clipping.
/// Nor does it wrap the text to its width on its own: `gizmo-ui` never measures text, so a box
/// sized by layout can be narrower than any word, and wrapping to it would cut every label into
/// single characters. Give the `Text` a [`max_width`](Text::max_width) — the box's width, if that
/// is what you want — and it wraps there.
///
/// [`BackgroundColor`](crate::ui::BackgroundColor) is drawn as a solid quad over the box, under
/// every glyph in the frame. It had been written and read by nothing since the crate existed.
/// Overlapping boxes are painted by [`ZIndex`](crate::ui::ZIndex) layer, and within a layer in
/// tree order — a parent under its children, an earlier sibling under a later one.
pub fn record_text(encoder: &mut wgpu::CommandEncoder, renderer: &mut Renderer, world: &World) {
    let texts = world.query::<&Text>();
    let boxes = ui_boxes(world);
    let fade = world
        .get_resource::<crate::renderer::screen_fade::ScreenFade>()
        .and_then(|f| f.overlay());
    // (a node with only a gradient, a border or a shadow is something to draw too)
    let styles = ui_box_styles(world);
    if texts.is_empty()
        && boxes.iter().all(|(_, _, _, bg, _)| bg.is_none())
        && styles.is_none()
        && fade.is_none()
    {
        // Nothing to draw — but the overlay draws from what was last uploaded, so forget it, or
        // a HUD removed this frame would stay on screen.
        if let Some(text) = renderer.text.as_mut() {
            text.begin_frame(&renderer.queue);
        }
        return;
    }
    let transforms = world.query::<&crate::prelude::GlobalTransform>();
    let screen = Vec2::new(renderer.config.width as f32, renderer.config.height as f32);

    // Split the borrow by hand: queueing needs `&mut` on the text renderer and `&` on the queue,
    // and both live on `Renderer`.
    let Renderer {
        text,
        queue,
        device,
        scene,
        post,
        depth_texture_view,
        ..
    } = renderer;
    let Some(text) = text.as_mut() else {
        return;
    };

    text.begin_frame(queue);
    let lookups = TextLookups::new(world);
    // Backgrounds first in the source too, though the renderer keeps them under the glyphs
    // whatever order they arrive in — `TextRenderer::queue_rect` says so.
    let mut styled_done: Option<Entity> = None;
    for (id, position, size, background, radius) in &boxes {
        // A node's own box with a border, rounded corners, a gradient or a shadow (the first box queued
        // for it: a slider's or a bar's fill after it stays a plain rect).
        if let Some(st) = styles
            .as_ref()
            .and_then(|s| s.get(id))
            .filter(|_| styled_done != Some(*id))
        {
            styled_done = Some(*id);
            text.set_layer(lookups.layer(*id));
            // Cut to the node that clips it (a scrolled list, `ClipContent`), shadow and all — its corners
            // rounded when the clipper's are (`overflow: hidden` on a rounded box).
            let shape = lookups.box_clip_shape(*id);
            text.set_clip(shape.map(|s| s.0));
            text.set_round_clip(shape);
            let alpha = lookups.opacity(*id);
            let fade = |mut c: Vec4| {
                c.w *= alpha;
                c
            };
            if let Some(sh) = st.shadow {
                text.queue_shadow(
                    *position,
                    *size,
                    st.radius,
                    fade(sh.0),
                    sh.1,
                    sh.2,
                    sh.3,
                    screen,
                );
            }
            let (from, to, horizontal) = match st.gradient {
                Some((f, t, h)) => (fade(f), fade(t), h),
                None => {
                    let c = background.unwrap_or(Vec4::ZERO);
                    (c, c, crate::renderer::text::GradientAxis::Vertical)
                }
            };
            // A frosted box fades as a whole (its colours unfaded, its opacity beside them).
            let (from, to, border, backdrop) = if st.backdrop > 0.0 {
                let (f, t) = match st.gradient {
                    Some((f, t, _)) => (f, t),
                    None => {
                        let c = st.fill.unwrap_or(Vec4::ZERO);
                        (c, c)
                    }
                };
                (
                    f,
                    t,
                    st.border.unwrap_or(Vec4::ZERO),
                    Some((st.backdrop, alpha)),
                )
            } else {
                (from, to, fade(st.border.unwrap_or(Vec4::ZERO)), None)
            };
            text.set_box_dashed(st.dashed);
            text.set_box_arc(st.arc);
            text.queue_box_over(
                *position,
                *size,
                from,
                to,
                horizontal,
                border,
                if st.border.is_some() {
                    st.border_width
                } else {
                    Vec4::ZERO
                },
                st.radius,
                backdrop,
                screen,
            );
            text.set_box_dashed(false);
            text.set_box_arc(1.0);
            // The outline: a ring `offset` out from the box, its corners grown with it (square ones stay square).
            if let Some((c, w, off)) = st.outline {
                let grow = off + w;
                let r = Vec4::from_array(st.radius.to_array().map(|r| {
                    if r > 0.0 {
                        (r + grow).max(0.0)
                    } else {
                        0.0
                    }
                }));
                let clear = Vec4::ZERO;
                text.queue_box_over(
                    *position - Vec2::splat(grow),
                    *size + Vec2::splat(2.0 * grow),
                    clear,
                    clear,
                    crate::renderer::text::GradientAxis::Vertical,
                    fade(c),
                    Vec4::splat(w),
                    r,
                    None,
                    screen,
                );
            }
            text.set_clip(None);
            text.set_round_clip(None);
            continue;
        }
        if let Some(color) = background {
            text.set_layer(lookups.layer(*id));
            let shape = lookups.box_clip_shape(*id);
            text.set_round_clip(shape);
            if *radius > 0.0 {
                text.set_clip(shape.map(|s| s.0));
                let clear = Vec4::ZERO;
                text.queue_box_over(
                    *position,
                    *size,
                    *color,
                    *color,
                    crate::renderer::text::GradientAxis::Vertical,
                    clear,
                    Vec4::ZERO,
                    Vec4::splat(*radius),
                    None,
                    screen,
                );
                text.set_clip(None);
            } else {
                text.queue_rect_clipped(*position, *size, *color, screen, shape.map(|s| s.0));
            }
            text.set_round_clip(None);
        }
    }

    #[cfg(feature = "ui")]
    let caret_now = world
        .get_resource::<crate::ui::TextCaretClock>()
        .map_or(0.0, |c| c.0);
    // (a set: with each text looked for among all the boxes, a list of a thousand labels took
    // milliseconds of every frame)
    let boxed: std::collections::HashSet<Entity> = boxes.iter().map(|b| b.0).collect();
    for (id, item) in world.query::<(Entity, &Text)>().iter() {
        // A label in a hidden panel (`Node::visible`) is not drawn — at its authored position it
        // would sit at the window's corner, which is where it was.
        if lookups.hidden(id) {
            continue;
        }
        // `TextSpace::needs_world_position` rather than a `match` here: the enum is
        // `#[non_exhaustive]`, so this file could only match it with a wildcard, and a wildcard is
        // where a third space would quietly become a HUD element. The decision lives beside the
        // enum, where it is a compile error instead.
        let (origin, anchor) = if item.space.needs_world_position() {
            let Some(t) = transforms.get(id) else {
                // A world label with no world position. Skipping is the honest answer: at the
                // origin it would sit somewhere plausible and wrong, which is harder to diagnose
                // than not being there.
                continue;
            };
            (t.matrix.w_axis.truncate(), None)
        } else {
            // A UI box on the same entity replaces the authored position. `factors()` is what
            // makes the text's own anchor pick the box's corner, so `Center` centres it in the
            // button rather than centring it on the button's top-left.
            let anchor = boxed
                .contains(&id)
                .then(|| ui_text_box(world, id))
                .flatten()
                .map(|(position, size)| position + size * item.anchor.factors());
            (Vec3::ZERO, anchor)
        };
        // A clipping UI box above it (or on it) cuts screen text to the box.
        let clip = if item.space.needs_world_position() {
            None
        } else {
            lookups.clip(id)
        };
        text.set_layer(lookups.layer(id));
        // A text field draws its value where its `Text` holds the placeholder; otherwise a
        // `LocalizedText` draws the current language's string (the placeholder too).
        // A `Typewriter` then shows only as much of that as it has typed.
        let field;
        let shown = lookups.shown(id);
        let shown = lookups
            .typed(id, shown.as_deref().unwrap_or(&item.content))
            .or(shown);
        let item = match shown {
            Some(shown) => {
                field = {
                    let mut t = item.clone();
                    t.content = shown;
                    t
                };
                &field
            }
            None => item,
        };
        // A label on a UI box grows with the layout's `UiScale`, as the box did, and fades with
        // its `UiTransform`s.
        let scaled;
        let alpha = lookups.opacity(id);
        let own_size = item.space.needs_world_position() || item.frame_pixels;
        let k = text_scale(world, anchor.is_some(), own_size);
        // A label on a scaled node (`UiTransform::scale`, its own or an ancestor's) is drawn at that scale.
        let ns = if anchor.is_some() {
            lookups.node_scale(id)
        } else {
            1.0
        };
        let k = if ns == 1.0 {
            k
        } else {
            Some(k.unwrap_or(1.0) * ns)
        };
        if is_out_of_view(item, k.unwrap_or(1.0), anchor, clip) {
            continue;
        }
        let item = match (k, alpha < 1.0) {
            (None, false) => item,
            (k, _) => {
                let mut t = scale_text(item, k.unwrap_or(1.0));
                t.color.w *= alpha;
                scaled = t;
                &scaled
            }
        };
        // A text field's text scrolls (`TextInput::scroll`) and shows only in its view — the content box for
        // one line, the padding box less its scrollbar for a textarea — wrapping narrower by the scrollbar while
        // that shows, whose thumb is drawn after it.
        #[cfg(feature = "ui")]
        let fielded;
        #[cfg(feature = "ui")]
        let (item, anchor, clip, thumb) =
            match (lookups.ui.inputs.get(id), lookups.ui.nodes.get(id), anchor) {
                (Some(f), Some(n), Some(at)) => {
                    let kk = k.unwrap_or(1.0);
                    let width = f
                        .scrollbar
                        .filter(|_| f.multiline)
                        .map_or(0.0, |b| b.width * kk);
                    let mut t = item.clone();
                    if f.bar_shown() {
                        t.max_width = t.max_width.map(|w| (w - width).max(1.0));
                    }
                    let view = if f.multiline {
                        [
                            n.position + Vec2::new(n.border.x, n.border.y),
                            n.position + n.size
                                - Vec2::new(
                                    n.border.z + if f.bar_shown() { width } else { 0.0 },
                                    n.border.w,
                                ),
                        ]
                    } else {
                        [
                            n.content_position(),
                            n.content_position() + n.content_size(),
                        ]
                    };
                    let clip = Some(match clip {
                        Some([lo, hi]) => [lo.max(view[0]), hi.min(view[1])],
                        None => view,
                    });
                    let thumb = f.scrollbar.filter(|_| f.bar_shown()).map(|b| {
                        let top = n.position.y + n.border.y;
                        let track = (n.size.y - n.border.y - n.border.w).max(1.0);
                        let total = track + f.scroll_max().y;
                        let len = (track * track / total).max(2.0 * b.width * kk).min(track);
                        let at = if f.scroll_max().y > 0.0 {
                            (track - len) * f.scroll().y / f.scroll_max().y
                        } else {
                            0.0
                        };
                        let x = n.position.x + n.size.x - n.border.z - width;
                        (
                            Vec2::new(x, top + at),
                            Vec2::new(width, len),
                            b.thumb * Vec4::new(1.0, 1.0, 1.0, alpha),
                            b.radius * kk,
                        )
                    });
                    fielded = t;
                    (&fielded, Some(at - f.scroll()), clip, thumb)
                }
                _ => (item, anchor, clip, None),
            };
        let round = if item.space.needs_world_position() {
            None
        } else {
            lookups.clip_shape(id)
        };
        text.set_round_clip(round);
        // A focused field's selection is drawn white on Chrome's highlight: its colour moves into spans so the
        // selected part can be another.
        #[cfg(feature = "ui")]
        let marks = lookups.field_marks(id, caret_now);
        #[cfg(feature = "ui")]
        let selected;
        #[cfg(feature = "ui")]
        let item = match marks.and_then(|m| m.1) {
            Some((a, b)) if item.spans.is_empty() => {
                let mut t = item.clone();
                let c = t.color;
                t.color = Vec4::new(1.0, 1.0, 1.0, c.w);
                let part = |start: usize, color: Vec4| {
                    let mut s = crate::renderer::components::TextSpan::new(start as u32);
                    s.color = color;
                    s
                };
                let own = Vec4::new(c.x, c.y, c.z, 1.0);
                t.spans = vec![part(0, own), part(a, Vec4::ONE), part(b, own)];
                selected = t;
                &selected
            }
            _ => item,
        };
        text.queue_clipped(queue, item, origin, anchor, screen, clip);
        // Its selection and caret, as a browser draws them: the selection behind the glyphs (a layer's
        // boxes are painted before its glyphs), the caret a UI pixel wide in the text's colour, both as tall
        // as the line's glyphs.
        #[cfg(feature = "ui")]
        if let Some((caret, sel)) = marks {
            if let Some((a, b)) = sel {
                for [lo, hi] in text.text_range_rects(item, anchor, screen, a, b) {
                    text.queue_rect_clipped(
                        lo,
                        hi - lo,
                        SELECTION_COLOR * Vec4::new(1.0, 1.0, 1.0, alpha),
                        screen,
                        clip,
                    );
                }
            }
            if let Some([lo, hi]) = caret.and_then(|c| {
                text.text_range_rects(item, anchor, screen, c, c)
                    .into_iter()
                    .next()
            }) {
                let w = lookups.ui.scale.max(1.0);
                let c = item
                    .spans
                    .first()
                    .map_or(item.color, |s| s.color * item.color);
                text.queue_rect_clipped(lo, Vec2::new(w, hi.y - lo.y), c, screen, clip);
            }
        }
        #[cfg(feature = "ui")]
        if let Some((at, size, color, radius)) = thumb {
            text.queue_box(
                at,
                size,
                color,
                color,
                crate::renderer::text::GradientAxis::Vertical,
                Vec4::ZERO,
                Vec4::ZERO,
                Vec4::splat(radius.min(size.x / 2.0)),
                screen,
            );
        }
        text.set_round_clip(None);
    }
    // Tooltips above every UI layer, under an open list: light text on a dark box beside the
    // pointer, in the element's own font and size, kept inside the window.
    let k = ui_text_scale(world).unwrap_or(1.0);
    for (id, pointer, content) in tooltips(world) {
        let Some(style) = texts.get(id) else { continue };
        // The element's font and size, nothing else of its style: top-left anchored and
        // left-aligned (`Text::screen`'s own), light, wrapped.
        let item = Text::screen(content, style.font, style.size_px * k, Vec2::ZERO)
            .with_color(Vec4::new(0.95, 0.95, 0.97, 1.0))
            .with_max_width(320.0 * k);
        let Some(l) =
            text.library()
                .layout_wrapped(item.font, item.size_px, &item.content, item.max_width)
        else {
            continue;
        };
        let (at, size) = tooltip_box(pointer, Vec2::new(l.width, l.height), 6.0 * k, screen);
        text.set_layer(i32::MAX - 2);
        text.queue_rect_clipped(at, size, Vec4::new(0.04, 0.045, 0.06, 0.94), screen, None);
        text.queue_clipped(
            queue,
            &item,
            Vec3::ZERO,
            Some(at + Vec2::splat(6.0 * k)),
            screen,
            None,
        );
    }
    // Open dropdown lists, above every UI layer (under the screen fade): a row per option, the
    // hovered one lighter and the selected one marked, labelled in the button's own `Text` style.
    for (id, rows) in dropdown_lists(world) {
        let Some(style) = texts.get(id) else { continue };
        text.set_layer(i32::MAX - 1);
        for (at, size, colour, _) in &rows {
            text.queue_rect_clipped(*at, *size, *colour, screen, None);
        }
        for (at, size, _, label) in rows {
            let mut item =
                ui_text_scale(world).map_or_else(|| style.clone(), |k| scale_text(style, k));
            item.content = label;
            let anchor = at + size * item.anchor.factors();
            text.queue_clipped(queue, &item, Vec3::ZERO, Some(anchor), screen, None);
        }
    }
    // The screen fade over everything: one rect the size of the target on the highest layer.
    if let Some(color) = fade {
        text.set_layer(i32::MAX);
        text.queue_rect_clipped(Vec2::ZERO, screen, color, screen, None);
    }
    text.upload(device, queue);
    // Screen text and UI backgrounds are drawn later, onto the final image, by the overlay in
    // `Renderer::run_post_processing`. This pass is only for world labels.
    if text.queued().0 == 0 {
        return;
    }

    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("Text Pass"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: &post.hdr_texture_view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Load,
                store: wgpu::StoreOp::Store,
            },
        })],
        // Loaded, not cleared: the world pipeline tests against the scene's own depth, which is
        // what puts a label behind the wall in front of it.
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view: depth_texture_view,
            depth_ops: Some(wgpu::Operations {
                load: wgpu::LoadOp::Load,
                store: wgpu::StoreOp::Store,
            }),
            stencil_ops: None,
        }),
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    text.render(&mut pass, scene.view_bind_group());
}

#[cfg(all(test, feature = "ui"))]
mod clip_tests {
    use super::*;
    use crate::core::hierarchy::HierarchyExt;
    use crate::ui::{ClipContent, Node};

    fn node(x: f32, y: f32, w: f32, h: f32) -> Node {
        Node {
            position: Vec2::new(x, y),
            size: Vec2::new(w, h),
            visible: true,
            ..Default::default()
        }
    }

    /// A press on a field finds the character boundary nearest it in the text as the draw places it: in the
    /// field's box, a 20 px synthetic glyph every 12 px.
    #[test]
    fn a_press_on_a_field_finds_the_nearest_character() {
        let mut lib = crate::renderer::text::FontLibrary::new();
        let font = lib
            .load(crate::renderer::text::synthetic::synthetic_face())
            .expect("the synthetic face parses");
        let hit = text_caret_hit(std::sync::Arc::new(lib));
        let mut world = World::new();
        let mut f = crate::ui::TextInput::new(0);
        f.value = "AAAA".into();
        let e = world.spawn_bundle((
            node(10.0, 40.0, 100.0, 30.0),
            Text::screen("", font, 20.0, Vec2::ZERO),
            f,
        ));
        let at = |x: f32| (hit.0)(&world, e, (x, 50.0));
        assert_eq!(at(10.0 + 2.0 * 12.0 + 1.0), Some(2));
        assert_eq!(
            at(10.0 + 2.0 * 12.0 + 7.0),
            Some(3),
            "past the middle of the third glyph: after it"
        );
        assert_eq!(
            (at(0.0), at(120.0)),
            (Some(0), Some(4)),
            "before and after the text"
        );
    }

    /// A clipping panel cuts what is under it to its box; a nested one narrows it to the
    /// intersection; a node that does not clip passes its parent's clip down; nothing above
    /// clips, nothing is cut.
    #[test]
    fn clips_are_the_intersection_of_the_clipping_ancestors() {
        let mut world = World::new();
        let panel = world.spawn_bundle((node(0.0, 0.0, 100.0, 100.0), ClipContent));
        let inner = world.spawn_bundle((node(50.0, 50.0, 200.0, 200.0), ClipContent));
        let plain = world.spawn_bundle((node(60.0, 60.0, 10.0, 10.0),));
        let label = world.spawn();
        world.add_child(panel, inner);
        world.add_child(inner, plain);
        world.add_child(plain, label);
        let loose = world.spawn_bundle((node(0.0, 0.0, 10.0, 10.0),));

        assert_eq!(
            TextLookups::new(&world).clip(panel),
            Some([Vec2::ZERO, Vec2::splat(100.0)])
        );
        assert_eq!(
            TextLookups::new(&world).clip(label),
            Some([Vec2::splat(50.0), Vec2::splat(100.0)]),
            "the intersection"
        );
        assert_eq!(
            TextLookups::new(&world).clip(plain),
            Some([Vec2::splat(50.0), Vec2::splat(100.0)])
        );
        assert_eq!(TextLookups::new(&world).clip(loose), None);
    }

    /// A slider is its box, then its fill: `value` of the width from the left, in its fill colour,
    /// queued after the background so it paints over it — and the label still finds the box.
    #[test]
    fn a_slider_adds_its_fill_after_its_box() {
        let mut world = World::new();
        let fill = Vec4::new(0.0, 1.0, 0.0, 1.0);
        let s = world.spawn_bundle((
            node(10.0, 20.0, 200.0, 30.0),
            crate::ui::BackgroundColor(Vec4::ONE),
            crate::ui::Slider::new(0.25).with_fill(fill),
        ));
        let boxes = ui_boxes(&world);
        assert_eq!(boxes.len(), 2);
        assert_eq!(
            boxes[0],
            (
                s,
                Vec2::new(10.0, 20.0),
                Vec2::new(200.0, 30.0),
                Some(Vec4::ONE),
                0.0
            )
        );
        assert_eq!(
            boxes[1],
            (
                s,
                Vec2::new(10.0, 20.0),
                Vec2::new(50.0, 30.0),
                Some(fill),
                0.0
            )
        );
    }

    /// Within a layer, boxes come out in tree order whatever tables the nodes live in: a parent
    /// before its children, siblings in `Children` order. Storage order put a slot over its item.
    #[test]
    fn ui_boxes_come_out_parent_before_child_whatever_the_archetype() {
        use crate::core::hierarchy::HierarchyExt;
        let mut world = World::new();
        // The item's table is created first, so storage order would yield it before its slot.
        let item = world.spawn_bundle((
            node(4.0, 4.0, 10.0, 10.0),
            crate::ui::BackgroundColor(Vec4::ONE),
            crate::ui::Clicked(false),
        ));
        let slot = world.spawn_bundle((
            node(0.0, 0.0, 18.0, 18.0),
            crate::ui::BackgroundColor(Vec4::ZERO),
        ));
        let second = world.spawn_bundle((
            node(20.0, 0.0, 18.0, 18.0),
            crate::ui::BackgroundColor(Vec4::ZERO),
        ));
        let other = world.spawn_bundle((
            node(40.0, 0.0, 18.0, 18.0),
            crate::ui::BackgroundColor(Vec4::ZERO),
            crate::ui::Clicked(false),
        ));
        world.add_child(slot, second);
        world.add_child(slot, item);
        let ids: Vec<Entity> = ui_boxes(&world).iter().map(|b| b.0).collect();
        assert_eq!(ids, vec![slot, second, item, other]);
    }

    /// Trees are painted in the order they were spawned, a screen spawned after another was taken
    /// off too: its first nodes get the freed ids back, at a higher generation, and ordered by
    /// `Entity` they came after its later, fresh ones — a game's panel was painted over its own
    /// buttons (2026-12-09).
    #[test]
    fn a_screen_spawned_after_another_is_painted_in_its_spawn_order() {
        let mut world = World::new();
        let box_at = |world: &mut World, x: f32| {
            world.spawn_bundle((
                node(x, 0.0, 10.0, 10.0),
                crate::ui::BackgroundColor(Vec4::ONE),
            ))
        };
        let menu: Vec<Entity> = (0..3).map(|i| box_at(&mut world, i as f32)).collect();
        // (taken off last to first: its ids come back in the other order)
        for e in menu.into_iter().rev() {
            world.despawn(e);
        }
        // Three recycled ids, then two fresh ones.
        let screen: Vec<Entity> = (0..5)
            .map(|i| box_at(&mut world, 10.0 * i as f32))
            .collect();
        assert!(
            screen[0] > screen[4],
            "the panel's recycled id orders after the fresh ones"
        );
        let ids: Vec<Entity> = ui_boxes(&world).iter().map(|b| b.0).collect();
        assert_eq!(ids, screen);
    }

    /// The same, drawn from a render world's copy: its allocator hands the ids out in the order it
    /// copies them, so the order is worked out on the game world and handed over (`UiRoots`).
    #[test]
    fn a_copy_paints_the_trees_in_the_game_worlds_spawn_order() {
        let mut world = World::new();
        let box_at = |world: &mut World, x: f32| {
            world.spawn_bundle((
                node(x, 0.0, 10.0, 10.0),
                crate::ui::BackgroundColor(Vec4::ONE),
            ))
        };
        let menu: Vec<Entity> = (0..3).map(|i| box_at(&mut world, i as f32)).collect();
        // (taken off last to first: its ids come back in the other order)
        for e in menu.into_iter().rev() {
            world.despawn(e);
        }
        // Boxes and buttons, two tables, which a copy fills one after the other.
        let screen: Vec<Entity> = (0..5)
            .map(|i| {
                let e = box_at(&mut world, 10.0 * i as f32);
                if i % 2 == 1 {
                    world.add_component(e, crate::ui::Clicked(false));
                }
                e
            })
            .collect();
        order_ui_roots(&mut world);
        let mut copy = World::new();
        super::super::render_world::render_extractor().run(&mut world, &mut copy);
        let ids: Vec<Entity> = ui_boxes(&copy).iter().map(|b| b.0).collect();
        assert_eq!(ids, screen);
    }

    /// A label scrolled away is left out only where none of its lines can show.
    #[test]
    fn a_label_is_skipped_only_where_no_line_of_it_can_be_in_its_list() {
        let font = crate::renderer::text::FontLibrary::default()
            .load(crate::renderer::text::synthetic::synthetic_face())
            .expect("the synthetic face parses");
        let clip = Some([Vec2::ZERO, Vec2::new(200.0, 100.0)]);
        let label = Text::screen("a\nb", font, 10.0, Vec2::ZERO);
        let is_out =
            |item: &Text, y: f32, clip| is_out_of_view(item, 2.0, Some(Vec2::new(50.0, y)), clip);
        for (y, out) in [
            (-81.0, true),
            (-79.0, false),
            (50.0, false),
            (179.0, false),
            (181.0, true),
        ] {
            assert_eq!(is_out(&label, y, clip), out, "{y}");
        }
        // With nothing to cut it, or where its lines are not known, it is drawn.
        assert!(!is_out(&label, 1000.0, None));
        assert!(!is_out_of_view(&label, 2.0, None, clip));
        assert!(!is_out(&label.with_max_width(50.0), 1000.0, clip));
    }

    /// A `UiTransform`'s opacity fades a box and everything under it — background, extra parts,
    /// children — multiplied down the tree.
    #[test]
    fn opacity_is_inherited_down_the_tree() {
        use crate::core::hierarchy::HierarchyExt;
        let mut world = World::new();
        let card = world.spawn_bundle((
            node(0.0, 0.0, 50.0, 50.0),
            crate::ui::BackgroundColor(Vec4::new(1.0, 0.0, 0.0, 1.0)),
            crate::ui::UiTransform {
                translation: Vec2::ZERO,
                opacity: 0.5,
                ..Default::default()
            },
        ));
        let face = world.spawn_bundle((
            node(5.0, 5.0, 40.0, 40.0),
            crate::ui::BackgroundColor(Vec4::new(0.0, 1.0, 0.0, 0.8)),
            crate::ui::ProgressBar {
                value: 1.0,
                fill: Vec4::ONE,
            },
            crate::ui::UiTransform {
                translation: Vec2::ZERO,
                opacity: 0.5,
                ..Default::default()
            },
        ));
        world.add_child(card, face);
        assert_eq!(TextLookups::new(&world).opacity(face), 0.25);
        let alphas: Vec<f32> = ui_boxes(&world).iter().map(|b| b.3.unwrap().w).collect();
        assert_eq!(alphas, vec![0.5, 0.2, 0.25]);
    }

    /// A tooltip's box sits below-right of the pointer, flips where it would leave the window, and
    /// never goes off the top-left.
    #[test]
    fn a_tooltip_box_stays_in_the_window() {
        let screen = Vec2::new(800.0, 600.0);
        let text = Vec2::new(100.0, 20.0);
        assert_eq!(
            tooltip_box(Vec2::new(100.0, 100.0), text, 5.0, screen),
            (Vec2::new(114.0, 120.0), Vec2::new(110.0, 30.0))
        );
        let (at, size) = tooltip_box(Vec2::new(780.0, 590.0), text, 5.0, screen);
        assert_eq!(at, Vec2::new(780.0 - 6.0 - 110.0, 590.0 - 6.0 - 30.0));
        assert!(at.x + size.x <= screen.x && at.y + size.y <= screen.y);
        let (at, _) = tooltip_box(Vec2::new(50.0, 5.0), Vec2::new(900.0, 700.0), 5.0, screen);
        assert_eq!(
            at,
            Vec2::ZERO,
            "too big for the window: pinned to its corner"
        );
    }

    /// A HUD line follows the display and a world label does not; a screen position stays where it
    /// is, because it is a place in the frame, while a pinned text's margin grows with its font.
    #[test]
    fn a_hud_line_scales_with_the_display_and_a_world_label_does_not() {
        use crate::core::window::DisplayScale;
        let mut world = World::new();
        assert_eq!(
            text_scale(&world, false, false),
            None,
            "no resource: nothing changes"
        );
        world.insert_resource(DisplayScale::from_window(800.0, 400.0, 1.0));
        assert_eq!(text_scale(&world, false, false), Some(2.0));
        assert_eq!(text_scale(&world, false, true), None);
        let font = crate::renderer::text::FontLibrary::default()
            .load(crate::renderer::text::synthetic::synthetic_face())
            .expect("the synthetic face parses");
        let pinned = scale_text(
            &Text::pinned_at("x", font, 22.0, Vec2::ZERO, Vec2::splat(16.0)),
            2.0,
        );
        assert_eq!(pinned.size_px, 44.0);
        assert_eq!(
            pinned.space.screen_point(Vec2::new(800.0, 600.0)),
            Some(Vec2::splat(32.0))
        );
        let placed = scale_text(&Text::screen("x", font, 22.0, Vec2::splat(16.0)), 2.0);
        assert_eq!(
            placed.space.screen_point(Vec2::new(800.0, 600.0)),
            Some(Vec2::splat(16.0))
        );
    }

    /// A label is measured once for as long as it is the same, and what is kept of those that are gone
    /// is let go.
    #[test]
    #[cfg(feature = "ui")]
    fn a_label_is_measured_again_when_it_changes_and_not_kept_when_it_is_gone() {
        let mut lib = crate::renderer::text::FontLibrary::default();
        let font = lib
            .load(crate::renderer::text::synthetic::synthetic_face())
            .expect("the synthetic face parses");
        let measure = text_content_measure(std::sync::Arc::new(lib)).0;
        let mut world = World::new();
        let label = |content: &str| Text::screen(content, font, 15.0, Vec2::ZERO);
        let entity = world.spawn_bundle((label("12"),));
        let short = measure(&world, entity).expect("a label");
        assert_eq!(measure(&world, entity), Some(short));
        world.add_component(entity, label("1250"));
        let long = measure(&world, entity).expect("a label");
        assert!((long.x - 2.0 * short.x).abs() < 0.1 && long.y == short.y);

        let mut known = MeasuredTexts::default();
        for _ in 0..1000 {
            let gone = world.spawn_bundle((label("1"),));
            known.take_in(&world, gone, &label("1"), short);
            world.despawn(gone);
        }
        known.take_in(&world, entity, &label("1250"), long);
        assert!(known.of.len() <= 256 && known.of.contains_key(&entity));
    }

    /// A label on a UI box sizes its box: an icon and a number in a row are as wide as the number
    /// is in the face it is drawn in (the synthetic face: every glyph one known advance), a wrapped paragraph as tall as its lines — measured with the
    /// same library the draw lays it out with, in the layout pass of the frame that changed it.
    #[test]
    #[cfg(feature = "ui")]
    fn a_label_on_a_ui_box_sizes_the_box() {
        use crate::renderer::components::Span;
        use crate::ui::{AlignItems, Node, Style, UiRect, Val};
        let mut lib = crate::renderer::text::FontLibrary::default();
        let font = lib
            .load(crate::renderer::text::synthetic::synthetic_face())
            .expect("the synthetic face parses");
        let fonts = std::sync::Arc::new(lib);
        let mut world = World::new();
        world.insert_resource(crate::core::window::WindowInfo {
            width: 800.0,
            height: 600.0,
        });
        world.insert_resource(crate::core::input::Input::new());
        let mut schedule = crate::core::system::Schedule::new();
        crate::ui::register(&mut world, &mut schedule);
        schedule.build();
        world.insert_resource(text_content_measure(fonts.clone()));
        let row = world.spawn_bundle((
            Style {
                column_gap: Val::Px(4.0),
                padding: UiRect::all(Val::Px(6.0)),
                align_items: Some(AlignItems::FlexStart),
                ..Default::default()
            },
            Node::default(),
        ));
        let icon = world.spawn_bundle((
            Style {
                width: Val::Px(20.0),
                height: Val::Px(20.0),
                ..Default::default()
            },
            Node::default(),
        ));
        let count = world.spawn_bundle((
            Style::default(),
            Node::default(),
            Text::screen("1250", font, 15.0, Vec2::ZERO),
        ));
        let para =
            "Bir köylü odun toplar, taş taşır ve evler kurar; uzun bir açıklama satırlara bölünür.";
        let desc = world.spawn_bundle((
            Style::default(),
            Node::default(),
            Text::screen(para, font, 12.0, Vec2::ZERO).with_max_width(160.0),
        ));
        for c in [icon, count, desc] {
            world.add_child(row, c);
        }
        schedule.run(&mut world, 0.016);
        let node = |w: &World, e| *w.query::<&Node>().get(e).unwrap();
        // (layout rounds to whole pixels, as taffy does)
        let near = |a: Vec2, b: Vec2| assert!((a - b).abs().max_element() <= 1.0, "{a} is not {b}");
        let one = fonts.layout_styled(font, 15.0, "1250", None, &[]).unwrap();
        assert!(
            one.width > 20.0,
            "four digits at 15 px are wider than 20 px: {}",
            one.width
        );
        near(node(&world, count).size, Vec2::new(one.width, one.height));
        let wrapped = fonts
            .layout_styled(font, 12.0, para, Some(160.0), &[])
            .unwrap();
        assert!(wrapped.lines > 1);
        near(
            node(&world, desc).size,
            Vec2::new(wrapped.width, wrapped.height),
        );
        near(
            node(&world, row).size,
            Vec2::new(
                6.0 + 20.0 + 4.0 + one.width + 4.0 + wrapped.width + 6.0,
                6.0 + wrapped.height + 6.0,
            ),
        );
        // Changed and laid out in the same frame; a bolder span is measured in its own size.
        world
            .query_mut::<&mut Text>()
            .get_mut(count)
            .unwrap()
            .content = "125000".into();
        schedule.run(&mut world, 0.016);
        let six = fonts
            .layout_styled(font, 15.0, "125000", None, &[])
            .unwrap();
        near(node(&world, count).size, Vec2::new(six.width, six.height));
        *world.query_mut::<&mut Text>().get_mut(count).unwrap() =
            Text::screen("", font, 15.0, Vec2::ZERO)
                .rich([Span::new("Can "), Span::new("2400").size(22.0)]);
        schedule.run(&mut world, 0.016);
        let rich = world.query::<&Text>().get(count).unwrap().clone();
        let laid = fonts
            .layout_styled(font, 15.0, &rich.content, None, &rich.style_runs())
            .unwrap();
        near(node(&world, count).size, Vec2::new(laid.width, laid.height));
        assert!(
            laid.height > one.height,
            "the 22 px run makes the line taller"
        );
    }

    /// A label on a UI box is drawn at the `UiScale` factor: its font and its wrap width, and
    /// nothing is cloned at a factor of one.
    #[test]
    fn ui_labels_follow_the_ui_scale() {
        let mut world = World::new();
        assert_eq!(ui_text_scale(&world), None);
        world.insert_resource(crate::ui::UiScale::fixed(1.0));
        assert_eq!(ui_text_scale(&world), None);
        world.insert_resource(crate::ui::UiScale::fixed(2.0));
        assert_eq!(ui_text_scale(&world), Some(2.0));
        let font = crate::renderer::text::FontLibrary::default()
            .load(crate::renderer::text::synthetic::synthetic_face())
            .expect("the synthetic face parses");
        let t = Text::screen("x", font, 20.0, Vec2::ZERO).with_max_width(100.0);
        let k = scale_text(&t, 2.0);
        assert_eq!((k.size_px, k.max_width), (40.0, Some(200.0)));
        // A span's own size and its inline box scale too: a note of sized spans was drawn at full size in a
        // UI at a third (2026-11-29, a browser game's).
        let mut sized = crate::renderer::components::TextSpan::new(0);
        sized.size_px = Some(12.5);
        sized.boxed =
            Some(crate::renderer::components::InlineBox::new(Vec4::ONE).border(1.0, Vec4::ONE));
        let mut t = t;
        t.spans = vec![sized];
        let k = scale_text(&t, 2.0);
        let b = k.spans[0].boxed.unwrap();
        assert_eq!((k.spans[0].size_px, b.border_width), (Some(25.0), 2.0));
    }

    /// A `LocalizedText` shows the current language's string, follows a language switch, and
    /// steps aside (the `Text` as authored) when there is no `Locale` — and the draw loop asks it.
    #[test]
    fn a_localized_label_follows_the_language() {
        use crate::app::locale::{Locale, LocalizedText};
        let mut world = World::new();
        let label = world.spawn_bundle((LocalizedText::new("menu.score").with_arg("n", 3),));
        resolve_localized_texts(&mut world);
        assert_eq!(
            TextLookups::new(&world).shown(label),
            None,
            "no locale: the Text as authored"
        );
        let mut locale = Locale::new("tr");
        locale.insert("tr", "menu.score", "Skor: {n}");
        locale.insert("en", "menu.score", "Score: {n}");
        world.insert_resource(locale);
        resolve_localized_texts(&mut world);
        assert_eq!(
            TextLookups::new(&world).shown(label).as_deref(),
            Some("Skor: 3")
        );
        world
            .get_resource_mut::<Locale>()
            .unwrap()
            .set_language("en");
        resolve_localized_texts(&mut world);
        assert_eq!(
            TextLookups::new(&world).shown(label).as_deref(),
            Some("Score: 3")
        );
        let plain = world.spawn();
        assert_eq!(TextLookups::new(&world).shown(plain), None);

        // A label written only when its string changes: a frame with nothing new leaves it alone.
        world.begin_change_frame(world.tick);
        resolve_localized_texts(&mut world);
        assert_eq!(
            world.query_filtered::<(Entity, &LocalizedLabel), gizmo_core::query::Changed<LocalizedLabel>>().iter().count(),
            0,
            "an unchanged label was written again"
        );

        // A missing key is recorded in the game's locale — by the preparation, which has it — and
        // the label goes with its `LocalizedText`, and with the locale.
        let lost = world.spawn_bundle((LocalizedText::new("menu.lost"),));
        resolve_localized_texts(&mut world);
        assert!(world
            .get_resource::<Locale>()
            .unwrap()
            .missing()
            .iter()
            .any(|k| k == "menu.lost"));
        world.remove_component::<LocalizedText>(lost);
        resolve_localized_texts(&mut world);
        assert_eq!(TextLookups::new(&world).shown(lost), None);
        world.remove_resource::<Locale>();
        resolve_localized_texts(&mut world);
        assert_eq!(
            TextLookups::new(&world).shown(label),
            None,
            "the locale went: the Text as authored"
        );

        let code: String = include_str!("text.rs")
            .split(concat!("mod ", "clip_tests"))
            .next()
            .unwrap_or("")
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        assert!(
            // `let shown =` is record_text's own line — the typewriter asks `shown(entity)`, so a
            // looser match would find that one and pass with the draw loop's removed. And `shown`
            // still answers from the label: the draw's lookup is the one this test measures above.
            code.contains(concat!("letshown=lookups", ".shown(id);"))
                && code.contains(concat!("self.labels", ".get(id).map(|l|l.0.clone())")),
            "record_text no longer draws localized labels"
        );
    }

    /// A progress bar is its box and then its fill; a toggle adds its check box, filled only while
    /// on.
    #[test]
    fn a_progress_bar_and_a_toggle_draw_their_parts() {
        let mut world = World::new();
        let bar = world.spawn_bundle((
            node(0.0, 0.0, 200.0, 20.0),
            crate::ui::ProgressBar::new(0.75),
        ));
        let boxes = ui_boxes(&world);
        assert_eq!(boxes.len(), 2);
        assert_eq!((boxes[1].0, boxes[1].2), (bar, Vec2::new(150.0, 20.0)));
        let off =
            world.spawn_bundle((node(0.0, 100.0, 200.0, 40.0), crate::ui::Toggle::new(false)));
        let on = world.spawn_bundle((node(0.0, 200.0, 200.0, 40.0), crate::ui::Toggle::new(true)));
        let boxes = ui_boxes(&world);
        let parts = |id: Entity| boxes.iter().filter(|b| b.0 == id).count();
        assert_eq!(
            (parts(off), parts(on)),
            (2, 3),
            "box + frame, and + mark when on"
        );
    }

    /// A stick's knob sits in the middle of its box at rest — and is a box after the stick's own.
    #[test]
    fn a_virtual_stick_draws_its_knob_in_the_middle_at_rest() {
        let mut world = World::new();
        let s = world.spawn_bundle((
            node(0.0, 0.0, 200.0, 100.0),
            crate::ui::VirtualStick::new(40.0),
        ));
        let boxes = ui_boxes(&world);
        assert_eq!(boxes.len(), 2);
        assert_eq!(boxes[1].0, s);
        assert_eq!(boxes[1].2, Vec2::splat(35.0));
        assert_eq!(boxes[1].1 + boxes[1].2 * 0.5, Vec2::new(100.0, 50.0));
    }

    /// A typewriter shows its label a character at a time, finishes once, skips, and starts a new
    /// string from the top — and the draw loop cuts the label to it.
    #[test]
    fn a_typewriter_types_finishes_and_restarts_on_a_new_line() {
        let mut world = World::new();
        let font = crate::renderer::text::FontLibrary::default()
            .load(crate::renderer::text::synthetic::synthetic_face())
            .expect("the synthetic face parses");
        let e = world.spawn_bundle((
            Text::screen("Merhaba", font, 10.0, Vec2::ZERO),
            Typewriter::new(10.0),
        ));
        let tw = |w: &World| *w.query::<&Typewriter>().get(e).unwrap();
        typewriter_system(&mut world, 0.35);
        assert_eq!(tw(&world).visible(), 3);
        assert_eq!(
            TextLookups::new(&world).typed(e, "Merhaba").as_deref(),
            Some("Mer")
        );
        typewriter_system(&mut world, 1.0);
        assert!(tw(&world).is_finished() && tw(&world).just_finished());
        typewriter_system(&mut world, 0.1);
        assert!(!tw(&world).just_finished(), "finished once");
        world.query_mut::<&mut Text>().get_mut(e).unwrap().content = "Yeni bir satır".into();
        typewriter_system(&mut world, 0.2);
        assert_eq!(tw(&world).visible(), 2, "a new line types from the top");
        world
            .query_mut::<&mut Typewriter>()
            .get_mut(e)
            .unwrap()
            .skip();
        typewriter_system(&mut world, 0.0);
        assert!(tw(&world).just_finished() && tw(&world).visible() == 14);

        let code: String = include_str!("text.rs")
            .split(concat!("mod ", "clip_tests"))
            .next()
            .unwrap_or("")
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        assert!(
            code.contains(concat!("lookups.typed(id,", "shown.as_deref()")),
            "record_text no longer cuts typed labels"
        );
    }

    /// A scrolling list clips like a `ClipContent` panel: its rows scroll out of sight.
    #[test]
    fn a_scroll_node_clips_its_children() {
        let mut world = World::new();
        let list =
            world.spawn_bundle((node(10.0, 10.0, 100.0, 50.0), crate::ui::Scroll::default()));
        let row = world.spawn_bundle((node(10.0, -20.0, 100.0, 40.0),));
        world.add_child(list, row);
        assert_eq!(
            TextLookups::new(&world).clip(row),
            Some([Vec2::splat(10.0), Vec2::new(110.0, 60.0)])
        );
    }
}
