//! What the player needs to see of the rules: rings under the selection, health bars, the box
//! being dragged, the ghost of a building being placed, and where the last order went — a ring
//! that shrinks away on the ground clicked, or around the thing clicked.
//!
//! Everything here is derived each frame from the [`Selection`], the [`RtsController`] and the
//! [`Placing`] resource; the overlay keeps no record of its own beyond which entity draws what.

use std::collections::{HashMap, HashSet};

use gizmo_core::component::{IsHidden, MeshSource};
use gizmo_core::input::Input;
use gizmo_core::HierarchyExt;
use gizmo_core::{Entity, World};
use gizmo_rts::{PlacementGrid, Placing, RtsController, Selectable, Selection};
use gizmo_ui::{BackgroundColor, Display, NodeBundle, PositionType, Style, UiRect, Val, ZIndex};

use crate::math::{Vec2, Vec3, Vec4};
use crate::renderer::components::{MaterialDesc, MeshRenderer};
use gizmo_physics_core::components::{GlobalTransform, Transform};

/// How full an entity's health is, `0..=1` (a component the game keeps up to date). Saved with a
/// scene.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct HealthBar {
    /// Remaining health as a share of the maximum.
    pub fraction: f32,
}
gizmo_core::impl_component!(HealthBar);

/// The colour of this entity's selection ring (its owner's colour, say); without it,
/// [`RtsStyle::ring`]. Saved with a scene.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RingColour(pub Vec4);
gizmo_core::impl_component!(RingColour);

/// Which health bars are drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum BarMode {
    /// Over the selection only.
    Selected,
    /// Over the selection and anything hurt.
    SelectedAndDamaged,
    /// Over everything with a [`HealthBar`].
    Always,
}

/// The overlays' look (a resource; [`rts_setup`](super::rts_setup) inserts the defaults).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RtsStyle {
    /// Ring colour for entities without a [`RingColour`].
    pub ring: Vec4,
    /// Health bar fill.
    pub bar_fill: Vec4,
    /// Health bar background.
    pub bar_back: Vec4,
    /// Health bar size, pixels.
    pub bar_size: Vec2,
    /// Which bars are drawn.
    pub bars: BarMode,
    /// The dragged box's fill.
    pub marquee: Vec4,
    /// The placement ghost over free cells.
    pub ghost_free: Vec4,
    /// The placement ghost over taken cells.
    pub ghost_blocked: Vec4,
    /// The ring marking where the last order went.
    pub order_mark: Vec4,
}

impl Default for RtsStyle {
    fn default() -> Self {
        Self {
            ring: Vec4::new(0.3, 1.0, 0.4, 1.0),
            bar_fill: Vec4::new(0.3, 0.85, 0.3, 1.0),
            bar_back: Vec4::new(0.0, 0.0, 0.0, 0.6),
            bar_size: Vec2::new(30.0, 5.0),
            bars: BarMode::Selected,
            marquee: Vec4::new(0.4, 0.8, 1.0, 0.25),
            ghost_free: Vec4::new(0.3, 1.0, 0.4, 0.45),
            ghost_blocked: Vec4::new(1.0, 0.25, 0.2, 0.45),
            order_mark: Vec4::new(1.0, 0.85, 0.25, 1.0),
        }
    }
}

/// Which entities draw which overlay (private: the overlay's own bookkeeping).
#[derive(Default)]
struct OverlayEntities {
    rings: HashMap<Entity, Entity>,
    bars: HashMap<Entity, (Entity, Entity)>,
    marquee: Option<Entity>,
    /// The placement ghosts, one pair `(free, blocked)` per cell or footprint shown — a line
    /// shows one per cell — kept and hidden when fewer are needed.
    ghosts: Vec<(Entity, Entity)>,
    /// The last order's mark.
    mark: Option<Entity>,
}

/// How long an order's mark shows, seconds.
pub const ORDER_MARK_S: f64 = 0.6;
/// The order mark's mesh: a ring with a band a seventh of its radius.
pub(super) const ORDER_MARK_MESH: &str = "torus_1_0.13_32_4";
/// The mark on open ground: its radius at first and at last, metres.
const MARK_GROUND: (f32, f32) = (1.1, 0.3);
/// The mark around a thing: how much wider than its ring it starts.
const MARK_AROUND: f32 = 1.6;
/// The health bars' [`ZIndex`] layer: under the HUD's default `0`.
pub(super) const BAR_LAYER: i32 = -1;

/// Brings the overlays up to date. Call it after [`rts_frame`](super::rts_frame) and the game's
/// update, before the frame is drawn. The game needs the `UiPlugin` for bars and the box.
pub fn rts_overlays(world: &mut World) {
    super::rts_setup(world);
    let mut entities = world
        .remove_resource::<OverlayEntities>()
        .unwrap_or_default();
    let style = *world.get_resource::<RtsStyle>().expect("rts_setup");
    // What is not drawn gets no ring and no bar: an enemy the fog of war hides (`IsHidden`) must not
    // be given away by its overlay.
    let hidden = crate::systems::render::collect_hidden(
        world,
        &world.query::<&gizmo_core::component::Children>(),
    );
    let shown = |e: &Entity| !hidden.contains(e);
    let selected: Vec<Entity> = world
        .get_resource::<Selection>()
        .map(|s| s.entities().iter().copied().filter(shown).collect())
        .unwrap_or_default();

    rings(world, &mut entities, &selected, &style);
    bars(world, &mut entities, &selected, &hidden, &style);
    marquee(world, &mut entities, &style);
    ghost(world, &mut entities, &style);
    order_mark(world, &mut entities, &style);
    world.insert_resource(entities);
}

/// Where an entity stands and its [`Selectable`], if it is still one.
fn footing(world: &World, e: Entity) -> Option<(Vec3, Selectable)> {
    let at = world.query::<&Transform>().get(e)?.position;
    Some((at, *world.query::<&Selectable>().get(e)?))
}

fn despawn(world: &mut World, e: Entity) {
    if let Some(e) = world.live(e) {
        world.despawn_recursive(e);
    }
}

fn rings(world: &mut World, entities: &mut OverlayEntities, selected: &[Entity], style: &RtsStyle) {
    let stale: Vec<Entity> = entities
        .rings
        .keys()
        .filter(|e| !selected.contains(e))
        .copied()
        .collect();
    for unit in stale {
        if let Some(ring) = entities.rings.remove(&unit) {
            despawn(world, ring);
        }
    }
    for &unit in selected {
        let Some((at, s)) = footing(world, unit) else {
            continue;
        };
        let colour = world
            .query::<&RingColour>()
            .get(unit)
            .map_or(style.ring, |c| c.0);
        let transform = Transform::new(Vec3::new(at.x, at.y + 0.02, at.z))
            .with_scale(Vec3::new(s.radius, 1.0, s.radius));
        match entities.rings.get(&unit) {
            Some(&ring) => {
                if let Some(mut t) = world.query_mut::<&mut Transform>().get_mut(ring) {
                    *t = transform;
                }
            }
            None => {
                let ring = world.spawn_bundle((
                    transform,
                    GlobalTransform::default(),
                    MeshSource(ring_mesh(s.radius)),
                    MaterialDesc::new().with_unlit(colour),
                    MeshRenderer::new(),
                ));
                entities.rings.insert(unit, ring);
            }
        }
    }
}

/// How thick a selection ring's band is, metres, whatever the ring's size.
const RING_BAND: f32 = 0.12;

/// A ring `radius` metres across (scaled by it): a torus whose tube, once scaled, is [`RING_BAND`]
/// thick. It was a flattened cylinder — a filled disc, which under a selected building covered its
/// whole footprint (Sovereignty, 2026-11-30). The tube is rounded to hundredths so rings of
/// near sizes share a mesh.
fn ring_mesh(radius: f32) -> String {
    let tube = (RING_BAND / radius.max(0.01)).clamp(0.01, 0.4);
    format!("torus_1_{:.2}_40_4", tube)
}

fn bars(
    world: &mut World,
    entities: &mut OverlayEntities,
    selected: &[Entity],
    hidden: &HashSet<Entity>,
    style: &RtsStyle,
) {
    let wanted: Vec<(Entity, f32)> = {
        let bars = world.query::<(Entity, &HealthBar)>();
        bars.iter()
            .filter(|(e, _)| !hidden.contains(e))
            .filter(|(e, h)| match style.bars {
                BarMode::Selected => selected.contains(e),
                BarMode::SelectedAndDamaged => selected.contains(e) || h.fraction < 1.0,
                BarMode::Always => true,
            })
            .map(|(e, h)| (e, h.fraction.clamp(0.0, 1.0)))
            .collect()
    };
    let stale: Vec<Entity> = entities
        .bars
        .keys()
        .filter(|e| !wanted.iter().any(|(w, _)| w == *e))
        .copied()
        .collect();
    for unit in stale {
        if let Some((back, _)) = entities.bars.remove(&unit) {
            despawn(world, back);
        }
    }
    // (the points below are window pixels; a node is placed in layout pixels)
    let k = gizmo_ui::window_px_per_layout_px(world);
    for (unit, fraction) in wanted {
        let Some((at, s)) = footing(world, unit) else {
            continue;
        };
        let (back, fill) = *entities.bars.entry(unit).or_insert_with(|| {
            let back = world.spawn_bundle(NodeBundle {
                style: Style {
                    position_type: PositionType::Absolute,
                    width: Val::Px(style.bar_size.x),
                    height: Val::Px(style.bar_size.y),
                    padding: UiRect::all(Val::Px(1.0)),
                    ..Default::default()
                },
                background_color: BackgroundColor(style.bar_back),
                ..Default::default()
            });
            let fill = world.spawn_bundle(NodeBundle {
                style: Style {
                    width: Val::Percent(100.0),
                    height: Val::Percent(100.0),
                    ..Default::default()
                },
                background_color: BackgroundColor(style.bar_fill),
                ..Default::default()
            });
            world.add_child(back, fill);
            // Under the game's HUD (layer 0): a unit walking behind a panel must not paint its bar
            // over the panel's buttons — and a bar spawned after the HUD otherwise did (Sovereignty,
            // 2026-12-09: the selection panel striped with its army's bars).
            world.add_component(world.live(back).expect("just spawned"), ZIndex(BAR_LAYER));
            (back, fill)
        });
        // Above the entity's head: twice its centre height.
        let screen =
            crate::pointer::world_to_screen(world, at + Vec3::Y * s.height * 2.0).map(|p| p / k);
        if let Some(mut node) = world.query_mut::<&mut Style>().get_mut(back) {
            match screen {
                Some(p) => {
                    node.display = Display::Flex;
                    node.inset = UiRect::new(
                        Val::Px(p.x - style.bar_size.x / 2.0),
                        Val::Auto,
                        Val::Px(p.y - style.bar_size.y),
                        Val::Auto,
                    );
                }
                None => node.display = Display::None,
            }
        }
        if let Some(mut node) = world.query_mut::<&mut Style>().get_mut(fill) {
            node.width = Val::Percent(fraction * 100.0);
        }
    }
}

fn marquee(world: &mut World, entities: &mut OverlayEntities, style: &RtsStyle) {
    let pointer = world.get_resource::<Input>().map(|i| {
        let (x, y) = i.mouse_position();
        Vec2::new(x, y)
    });
    let k = gizmo_ui::window_px_per_layout_px(world);
    let rect = pointer
        .and_then(|p| world.get_resource::<RtsController>()?.dragging(p))
        .map(|(min, max)| (min / k, max / k));
    let node = *entities.marquee.get_or_insert_with(|| {
        let node = world.spawn_bundle(NodeBundle {
            style: Style {
                position_type: PositionType::Absolute,
                display: Display::None,
                ..Default::default()
            },
            background_color: BackgroundColor(style.marquee),
            ..Default::default()
        });
        world.add_component(world.live(node).expect("just spawned"), ZIndex(10));
        node
    });
    if let Some(mut s) = world.query_mut::<&mut Style>().get_mut(node) {
        match rect {
            Some((min, max)) => {
                s.display = Display::Flex;
                s.inset = UiRect::new(Val::Px(min.x), Val::Auto, Val::Px(min.y), Val::Auto);
                s.width = Val::Px(max.x - min.x);
                s.height = Val::Px(max.y - min.y);
            }
            None => s.display = Display::None,
        }
    }
}

/// The last order's ring, shrinking for [`ORDER_MARK_S`]: on the ground clicked, or around the
/// thing clicked, at its feet. One ring, made once, hidden in between.
fn order_mark(world: &mut World, entities: &mut OverlayEntities, style: &RtsStyle) {
    let now = world
        .get_resource::<super::frame::RtsClock>()
        .map_or(0.0, |c| c.0);
    let shown = world
        .get_resource::<super::frame::OrderMark>()
        .map(|m| *m)
        .filter(|m| now - m.at < ORDER_MARK_S)
        .and_then(|m| {
            let t = ((now - m.at) / ORDER_MARK_S) as f32;
            match m.target {
                gizmo_rts::OrderTarget::Ground(at) => {
                    Some((at, MARK_GROUND.0 + (MARK_GROUND.1 - MARK_GROUND.0) * t))
                }
                gizmo_rts::OrderTarget::Entity(e) => footing(world, e)
                    .map(|(at, s)| (at, s.radius * (MARK_AROUND - (MARK_AROUND - 1.0) * t))),
                // A kind of target this overlay does not know how to mark yet.
                _ => None,
            }
        });
    let ring = *entities.mark.get_or_insert_with(|| {
        world.spawn_bundle((
            Transform::default(),
            GlobalTransform::default(),
            MeshSource(ORDER_MARK_MESH.into()),
            MaterialDesc::new().with_unlit(style.order_mark),
            MeshRenderer::new(),
            IsHidden,
        ))
    });
    let Some(ring) = world.live(ring) else { return };
    let hidden = world.query::<&IsHidden>().get(ring).is_some();
    match shown {
        Some((at, radius)) => {
            if let Some(mut t) = world.query_mut::<&mut Transform>().get_mut(ring) {
                *t = Transform::new(Vec3::new(at.x, at.y + 0.05, at.z))
                    .with_scale(Vec3::new(radius, 1.0, radius));
            }
            if hidden {
                world.remove_component::<IsHidden>(ring);
            }
        }
        None if !hidden => world.add_component(ring, IsHidden),
        None => {}
    }
}

fn ghost(world: &mut World, entities: &mut OverlayEntities, style: &RtsStyle) {
    let placing = world.get_resource::<Placing>().map(|p| *p);
    let ground = world
        .get_resource::<super::RtsBindings>()
        .map_or(0.0, |b| b.ground_height);
    // Where a touch left it (the finger may be on the confirm button by now), else under the cursor.
    let held = placing
        .zip(world.get_resource::<PlacementGrid>())
        .and_then(|(p, grid)| p.held_at(&grid))
        .map(|at| {
            let y = world
                .get_resource::<crate::terrain::HeightField>()
                .map_or(ground, |f| f.height_at(at.x, at.z));
            Vec3::new(at.x, y, at.z)
        });
    let cursor = held.or_else(|| super::ground_under_cursor(world, ground));
    // On hills, the ghost sits at the height under the cursor.
    let ground = cursor.map_or(ground, |c| c.y);
    let shown: Vec<(Transform, bool)> =
        match (placing, cursor, world.get_resource::<PlacementGrid>()) {
            (Some(p), Some(at), Some(grid)) => p
                .cells(&grid, at)
                .into_iter()
                .map(|cells| {
                    let size = Vec3::new(
                        cells.width as f32 * grid.cell,
                        0.2,
                        cells.depth as f32 * grid.cell,
                    );
                    (
                        Transform::new(grid.centre_of(cells) + Vec3::Y * (ground + 0.1))
                            .with_scale(size * 0.5),
                        grid.fits(cells, p.footing),
                    )
                })
                .collect(),
            _ => Vec::new(),
        };
    // Two ghosts per cell, one per colour, made as needed and kept: the one that applies is shown
    // and moved, the other hidden. Re-tinting one ghost would mean a material of its own per frame.
    while entities.ghosts.len() < shown.len() {
        let make = |world: &mut World, colour: Vec4| {
            world.spawn_bundle((
                Transform::default(),
                GlobalTransform::default(),
                MeshSource("standard_cube".into()),
                MaterialDesc::new().with_unlit(colour),
                MeshRenderer::new(),
                IsHidden,
            ))
        };
        let pair = (
            make(world, style.ghost_free),
            make(world, style.ghost_blocked),
        );
        entities.ghosts.push(pair);
    }
    for (i, &(free, blocked)) in entities.ghosts.iter().enumerate() {
        let here = shown.get(i).copied();
        for (ghost, wanted) in [
            (free, here.map(|(_, ok)| ok)),
            (blocked, here.map(|(_, ok)| !ok)),
        ] {
            let Some(ghost) = world.live(ghost) else {
                continue;
            };
            let visible = wanted == Some(true);
            let hidden = world.query::<&IsHidden>().get(ghost).is_some();
            if visible {
                if let (Some(mut t), Some((transform, _))) =
                    (world.query_mut::<&mut Transform>().get_mut(ghost), here)
                {
                    *t = transform;
                }
            }
            if visible && hidden {
                world.remove_component::<IsHidden>(ghost);
            } else if !visible && !hidden {
                world.add_component(ghost, IsHidden);
            }
        }
    }
}

#[cfg(all(test, feature = "scene"))]
mod tests {
    use super::*;
    use crate::scene::scene::SceneData;

    /// A unit's selectability, its bar and its ring colour survive a save and a load.
    #[test]
    fn a_units_rts_components_round_trip_through_a_scene() {
        let mut world = World::new();
        let selectable = Selectable::click_only(7, 0.8, 1.2);
        let bar = HealthBar { fraction: 0.4 };
        let ring = RingColour(Vec4::new(0.1, 0.2, 0.9, 1.0));
        world.spawn_bundle((
            Transform::new(Vec3::new(3.0, 0.0, -2.0)),
            GlobalTransform::default(),
            selectable,
            bar,
            ring,
        ));

        let registry = crate::full_scene_registry();
        let path =
            std::env::temp_dir().join(format!("gizmo_rts_round_trip_{}.scene", std::process::id()));
        let path = path.to_string_lossy().to_string();
        SceneData::save(&world, &path, &registry).expect("save");
        let mut reopened = World::new();
        let loaded = SceneData::load_into(&path, &mut reopened, &registry);
        let _ = std::fs::remove_file(&path);
        loaded.expect("load");

        let found = reopened
            .query::<(&Selectable, &HealthBar, &RingColour)>()
            .iter()
            .map(|(s, b, r)| (*s, *b, *r))
            .next();
        assert_eq!(found, Some((selectable, bar, ring)));
    }
}
