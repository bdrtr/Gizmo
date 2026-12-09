use crate::EditorState;
use gizmo_core::World;

/// Draws the scene view tab: the rendered viewport, the transform gizmo over it, and the input
/// that turns a click into a pick or a drag into a rubber band.
pub fn ui_scene_view(ui: &mut egui::Ui, world: &World, state: &mut EditorState) {
    state.scene_view_visible = true;

    let response = ui.allocate_response(ui.available_size(), egui::Sense::click_and_drag());
    let rect = response.rect;

    state.scene_view_rect = Some(rect);

    if let Some(texture_id) = state.scene_texture_id {
        let mut mesh = egui::Mesh::with_texture(texture_id);
        mesh.add_rect_with_uv(
            rect,
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            egui::Color32::WHITE,
        );
        ui.painter().add(mesh);
    } else {
        ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
            ui.centered_and_justified(|ui| {
                ui.label(
                    egui::RichText::new("Gizmo Scene View")
                        .color(egui::Color32::from_white_alpha(50)),
                );
            });
        });
    }

    draw_viewport_overlays(ui, world, state, rect);
    let axis_gizmo_hot = draw_axis_gizmo(
        ui,
        state,
        rect,
        response.clicked_by(egui::PointerButton::Primary),
    );

    camera_input(ui, &response, state);
    drop_dragged_asset(ui, rect, state);
    let gizmo_interacted = transform_gizmo(ui, world, state, rect);

    // --- RUBBER BAND (KUTU İLE ÇOKLU SEÇİM) ---
    let is_dragging_gizmo = gizmo_interacted || !state.scene.gizmo_original_transforms.is_empty();
    rubber_band(ui, &response, state, !is_dragging_gizmo && !axis_gizmo_hot);

    // F: the camera focuses on the selection, smoothly (`focus_target`). Here alone: the studio's
    // shortcuts took F too and teleported the camera on the same press.
    if !ui.ctx().egui_wants_keyboard_input() && ui.input(|i| i.key_pressed(egui::Key::F)) {
        if let Some(center) = selection_center(world, state) {
            state.camera.focus_target = Some(center);
        }
    }
}

/// The centre of the selection in the world: the mean of the selected entities' world positions.
///
/// A child's `Transform` is local to its parent, so the world position is its `GlobalTransform`'s,
/// which the frame's propagation keeps; an entity without one is read from its `Transform`. The
/// focus went to the primary's local position, which for a child of anything that is not at the
/// origin is somewhere else entirely.
fn selection_center(world: &World, state: &EditorState) -> Option<gizmo_math::Vec3> {
    let globals = world.query::<&gizmo_physics_core::components::GlobalTransform>();
    let transforms = world.query::<&gizmo_physics_core::Transform>();
    let positions: Vec<gizmo_math::Vec3> = state
        .selection
        .entities
        .iter()
        .filter_map(|&e| {
            globals
                .get(e)
                .map(|g| g.matrix.w_axis.truncate())
                .or_else(|| transforms.get(e).map(|t| t.position))
        })
        .collect();
    (!positions.is_empty())
        .then(|| positions.iter().copied().sum::<gizmo_math::Vec3>() / positions.len() as f32)
}

/// The viewport's camera input: the pointer's NDC, fly mode, look, pan, orbit and zoom — all
/// cleared while the pointer is elsewhere.
fn camera_input(ui: &egui::Ui, response: &egui::Response, state: &mut EditorState) {
    let rect = response.rect;
    let (interact_pos, alt_pressed, scroll_y) = ui.input(|i| {
        (
            i.pointer.interact_pos(),
            i.modifiers.alt,
            i.smooth_scroll_delta.y,
        )
    });

    if response.contains_pointer() || response.dragged() {
        if let Some(pos) = interact_pos {
            // Fare sahne içinde veya sürükleniyor ise NDC (-1.0 ile 1.0) hesapla
            let nx = ((pos.x - rect.left()) / rect.width()) * 2.0 - 1.0;
            let ny = 1.0 - ((pos.y - rect.top()) / rect.height()) * 2.0;

            state.mouse_ndc = Some(gizmo_math::Vec2::new(nx, ny));
        }

        // Fly mode: right button DOWN on the viewport. `is_pointer_button_down_on` rather than
        // `dragged_by`, because a drag only counts once the pointer has moved past egui's
        // threshold — and flying with WASD while holding the mouse perfectly still is the normal
        // case, not an edge one.
        state.camera.fly_active =
            response.is_pointer_button_down_on() && ui.input(|i| i.pointer.secondary_down());

        // Sağ tık kamerayı çevirmek için (Egui ham input'u yuttuğu için burdan geçirmeliyiz)
        let drag = |button| {
            response.dragged_by(button).then(|| {
                let delta = response.drag_delta();
                gizmo_math::Vec2::new(delta.x, delta.y)
            })
        };
        state.camera.look_delta = drag(egui::PointerButton::Secondary);
        // Orta tık kamerayı kaydırmak (Pan) için
        state.camera.pan_delta = drag(egui::PointerButton::Middle);
        // Alt + Sol Tık Orbit için
        state.camera.orbit_delta = if alt_pressed {
            drag(egui::PointerButton::Primary)
        } else {
            None
        };
        // Scroll Zoom için
        state.camera.scroll_delta = (scroll_y.abs() > 0.0).then_some(scroll_y);
    } else {
        state.mouse_ndc = None;
        state.camera.fly_active = false;
        state.camera.look_delta = None;
        state.camera.pan_delta = None;
        state.camera.orbit_delta = None;
        state.camera.scroll_delta = None;
    }
}

/// An asset dragged from the browser and released over the viewport: spawned where the pointer
/// meets the ground plane (`y = 0`), snapped when snapping is on.
fn drop_dragged_asset(ui: &egui::Ui, rect: egui::Rect, state: &mut EditorState) {
    let Some(dragged_path) = state.dragged_asset.clone() else {
        return;
    };
    if !ui.input(|i| i.pointer.any_released()) {
        return;
    }
    let latest_pos = ui.input(|i| i.pointer.latest_pos());
    let in_scene = latest_pos.map(|p| rect.contains(p)).unwrap_or(false);

    if in_scene {
        let mut spawn_pos = gizmo_math::Vec3::ZERO;

        // Fare pozisyonuna göre yer düzlemi (Y=0) ile kesişimi hesapla
        if let (Some(ndc), Some(view_mat), Some(proj_mat)) =
            (state.mouse_ndc, state.camera.view, state.camera.proj)
        {
            let view_proj_inv = (proj_mat * view_mat).inverse();
            let ray = gizmo_math::Ray::from_ndc(ndc, view_proj_inv);

            if ray.direction.y.abs() > 1e-4 {
                let t = -ray.origin.y / ray.direction.y;
                if t > 0.0 {
                    let raw_pos = ray.at(t);
                    let snap = if state.prefs.snap_enabled {
                        state.prefs.snap_translate
                    } else {
                        0.0
                    };
                    if snap > 0.0 {
                        spawn_pos = gizmo_math::Vec3::new(
                            (raw_pos.x / snap).round() * snap,
                            0.0,
                            (raw_pos.z / snap).round() * snap,
                        );
                    } else {
                        spawn_pos = gizmo_math::Vec3::new(raw_pos.x, 0.0, raw_pos.z);
                    }
                }
            }
        }

        state.log_info(&format!(
            "Model sahneye bırakıldı: {} ({:.1}, {:.1}, {:.1})",
            dragged_path, spawn_pos.x, spawn_pos.y, spawn_pos.z
        ));
        state.add_asset_to_scene(dragged_path, Some(spawn_pos));
    }
    state.dragged_asset = None; // Her ihtimale karşı sıfırla
}

/// A `glam` matrix as the row-major `f64` matrix `transform-gizmo` takes.
fn row_matrix(m: gizmo_math::Mat4) -> transform_gizmo_egui::mint::RowMatrix4<f64> {
    use transform_gizmo_egui::mint::Vector4;
    let c = m.to_cols_array_2d();
    let row = |r: usize| Vector4 {
        x: c[0][r] as f64,
        y: c[1][r] as f64,
        z: c[2][r] as f64,
        w: c[3][r] as f64,
    };
    transform_gizmo_egui::mint::RowMatrix4 {
        x: row(0),
        y: row(1),
        z: row(2),
        w: row(3),
    }
}

/// The handles the toolbar's gizmo mode shows.
fn gizmo_modes(
    mode: crate::editor_state::GizmoMode,
) -> transform_gizmo_egui::EnumSet<transform_gizmo_egui::GizmoMode> {
    use transform_gizmo_egui::GizmoMode as M;
    let set = |modes: &[M]| modes.iter().copied().collect();
    match mode {
        crate::editor_state::GizmoMode::Translate => set(&[
            M::TranslateX,
            M::TranslateY,
            M::TranslateZ,
            M::TranslateXY,
            M::TranslateYZ,
            M::TranslateXZ,
        ]),
        crate::editor_state::GizmoMode::Rotate => set(&[M::RotateX, M::RotateY, M::RotateZ]),
        crate::editor_state::GizmoMode::Scale => {
            set(&[M::ScaleX, M::ScaleY, M::ScaleZ, M::ScaleUniform])
        }
        crate::editor_state::GizmoMode::Select => M::all(),
    }
}

/// The transform gizmo over the selection: its configuration from the camera, the toolbar and the
/// snap preferences, then the drag, which moves every selected entity and, when it ends, records
/// one undoable change. Returns whether the gizmo took the pointer this frame.
fn transform_gizmo(
    ui: &mut egui::Ui,
    world: &World,
    state: &mut EditorState,
    rect: egui::Rect,
) -> bool {
    let (Some(view_mat), Some(proj_mat)) = (state.camera.view, state.camera.proj) else {
        return false;
    };
    if state.selection.entities.is_empty() {
        return false;
    }
    // SAFETY: editor UI runs single-threaded in the egui draw; no concurrent World access.
    let mut transforms = unsafe { world.query_unchecked::<&mut gizmo_physics_core::Transform>() };

    let Some(primary_id) = state.primary_selection() else {
        return false;
    };
    if transforms.get_mut(primary_id).is_none() {
        return false;
    }

    use transform_gizmo_egui::math::Transform as GizmoTransform;
    use transform_gizmo_egui::prelude::*;

    let gizmo_orientation = if state.gizmo_local_space {
        GizmoOrientation::Local
    } else {
        GizmoOrientation::Global
    };

    let is_ctrl = ui.input(|i| i.modifiers.ctrl);
    let snap_enabled = snap_active(state.prefs.snap_enabled, is_ctrl);
    let snap_distance = if snap_enabled {
        state.prefs.snap_translate
    } else {
        0.0
    };
    let snap_angle = if snap_enabled {
        state.prefs.snap_rotate_deg.to_radians()
    } else {
        0.0
    };
    let snap_scale = if snap_enabled {
        state.prefs.snap_scale
    } else {
        0.0
    };

    let config = GizmoConfig {
        view_matrix: row_matrix(view_mat),
        projection_matrix: row_matrix(proj_mat),
        viewport: transform_gizmo_egui::math::Rect::from_min_max(
            transform_gizmo_egui::math::Pos2::new(rect.min.x, rect.min.y),
            transform_gizmo_egui::math::Pos2::new(rect.max.x, rect.max.y),
        ),
        modes: gizmo_modes(state.gizmo_mode),
        orientation: gizmo_orientation,
        // `snapping` is the gate: `transform-gizmo` reads `snap_distance`,
        // `snap_angle` and `snap_scale` ONLY inside `if config.snapping` (see
        // subgizmo/{translation,rotation,scale}.rs in the crate). It was never
        // assigned here, so `..Default::default()` supplied `false` and all three
        // settings — a preferences panel with three sliders and a Ctrl modifier
        // already wired below — were computed every frame and thrown away.
        snapping: snap_enabled,
        snap_distance,
        snap_angle,
        snap_scale,
        visuals: transform_gizmo_egui::GizmoVisuals {
            gizmo_size: state.prefs.gizmo_size,
            ..Default::default()
        },
        ..Default::default()
    };
    state.transform_gizmo.update_config(config);

    // Tüm seçili objelerin transformlarını topla — in the world: the gizmo stands where the entity
    // is drawn, and a child's `Transform` is local to its parent's frame (`frames`).
    let mut gizmo_transforms = Vec::new();
    let mut selected_ids = Vec::new();
    let mut frames = Vec::new();

    for &id in state.selection.entities.iter() {
        if let Some(local) = transforms.get_mut(id).map(|t| *t) {
            let Some(frame) = crate::carried_bodies::parent_frame(world, id) else {
                continue;
            };
            let t = if frame == gizmo_math::Mat4::IDENTITY {
                local
            } else {
                in_frame(frame, &local)
            };
            frames.push(frame);
            let translation = transform_gizmo_egui::mint::Vector3 {
                x: t.position.x as f64,
                y: t.position.y as f64,
                z: t.position.z as f64,
            };
            let rotation = transform_gizmo_egui::mint::Quaternion {
                v: transform_gizmo_egui::mint::Vector3 {
                    x: t.rotation.x as f64,
                    y: t.rotation.y as f64,
                    z: t.rotation.z as f64,
                },
                s: t.rotation.w as f64,
            };
            let scale = transform_gizmo_egui::mint::Vector3 {
                x: t.scale.x as f64,
                y: t.scale.y as f64,
                z: t.scale.z as f64,
            };

            gizmo_transforms.push(GizmoTransform::from_scale_rotation_translation(
                scale,
                rotation,
                translation,
            ));
            selected_ids.push(id);
        }
    }

    use transform_gizmo_egui::GizmoExt;
    if state.gizmo_mode == crate::editor_state::GizmoMode::Select || gizmo_transforms.is_empty() {
        return false;
    }
    let is_primary_down = ui.input(|i| i.pointer.primary_down());

    if let Some((_result, new_transforms)) = state.transform_gizmo.interact(ui, &gizmo_transforms) {
        // Undo (Geri Al) için harekete başlarken ilk değerleri sakla — the dragged entities' and the
        // bodies they carry (`carried_bodies`), so one Ctrl+Z puts the bodies back too.
        let mut recorded = selected_ids.clone();
        for &id in &selected_ids {
            recorded.extend(crate::carried_bodies::bodies_under(
                world,
                id,
                &selected_ids,
            ));
        }
        remember_originals(
            &mut state.scene.gizmo_original_transforms,
            &recorded,
            |id| transforms.get_mut(id).map(|t| *t),
        );

        for (i, new_t) in new_transforms.iter().enumerate() {
            let (Some(&entity_id), Some(&frame)) = (selected_ids.get(i), frames.get(i)) else {
                continue;
            };
            let Some(before) = transforms.get_mut(entity_id).map(|t| *t) else {
                continue;
            };
            let nt: transform_gizmo_egui::mint::Vector3<f64> = new_t.translation;
            let nr: transform_gizmo_egui::mint::Quaternion<f64> = new_t.rotation;
            let ns: transform_gizmo_egui::mint::Vector3<f64> = new_t.scale;
            let mut placed = before;
            placed.position = gizmo_math::Vec3::new(nt.x as f32, nt.y as f32, nt.z as f32);
            placed.rotation = gizmo_math::Quat::from_xyzw(
                nr.v.x as f32,
                nr.v.y as f32,
                nr.v.z as f32,
                nr.s as f32,
            );
            placed.scale = gizmo_math::Vec3::new(ns.x as f32, ns.y as f32, ns.z as f32);
            // Back into the parent's frame; a root's and a body's frame is the world, written as it is.
            let mut after = if frame == gizmo_math::Mat4::IDENTITY {
                placed
            } else if frame.determinant().abs() > f32::EPSILON {
                in_frame(frame.inverse(), &placed)
            } else {
                continue;
            };
            after.update_local_matrix();
            let carried =
                crate::carried_bodies::carried(world, entity_id, &before, &after, &selected_ids);
            if let Some(mut t) = transforms.get_mut(entity_id) {
                *t = after;
            }
            for (body, _, next) in carried {
                if let Some(mut t) = transforms.get_mut(body) {
                    *t = next;
                }
            }
        }
        return true;
    }
    if !is_primary_down && !state.scene.gizmo_original_transforms.is_empty() {
        // Fare bırakıldı (Sürükleme bitti), tüm değişiklikleri History'ye bas
        let changes = changed_transforms(&mut state.scene.gizmo_original_transforms, |id| {
            transforms.get_mut(id).map(|t| *t)
        });
        if !changes.is_empty() {
            let count = changes.len();
            state
                .history
                .push(crate::history::EditorAction::TransformsChanged { changes });
            state.status_message =
                format!("💾 {} obje değiştirildi (Geri Almak için Ctrl+Z)", count);
        }
    }
    false
}

/// `t` carried into the frame `frame` maps from: `frame * t`, as a `Transform`. A shear (a
/// non-uniform scale under a rotation) has no `Transform`, and the nearest one is kept.
fn in_frame(
    frame: gizmo_math::Mat4,
    t: &gizmo_physics_core::Transform,
) -> gizmo_physics_core::Transform {
    let local = gizmo_math::Mat4::from_scale_rotation_translation(t.scale, t.rotation, t.position);
    let (scale, rotation, position) = (frame * local).to_scale_rotation_translation();
    let mut out = *t;
    out.position = position;
    out.rotation = rotation.normalize();
    out.scale = scale;
    out
}

/// A gizmo drag's first frame: each dragged entity's transform before the drag, for its undo.
///
/// Keyed by the ENTITY, generation and all. It was keyed `Entity::new(id, 0)`, and the query that
/// reads the transform back at the drag's end compares generations: an entity on a reused id
/// (generation 1 or more) was moved and never recorded, so Ctrl+Z did not undo it.
fn remember_originals(
    originals: &mut std::collections::HashMap<
        gizmo_core::entity::Entity,
        gizmo_physics_core::Transform,
    >,
    dragged: &[gizmo_core::entity::Entity],
    mut current: impl FnMut(gizmo_core::entity::Entity) -> Option<gizmo_physics_core::Transform>,
) {
    if !originals.is_empty() {
        return;
    }
    for &id in dragged {
        if let Some(t) = current(id) {
            originals.insert(id, t);
        }
    }
}

/// A gizmo drag's end: `(entity, before, after)` for every dragged entity it moved, and the
/// originals cleared.
fn changed_transforms(
    originals: &mut std::collections::HashMap<
        gizmo_core::entity::Entity,
        gizmo_physics_core::Transform,
    >,
    mut current: impl FnMut(gizmo_core::entity::Entity) -> Option<gizmo_physics_core::Transform>,
) -> Vec<(
    gizmo_core::entity::Entity,
    gizmo_physics_core::Transform,
    gizmo_physics_core::Transform,
)> {
    let mut changes = Vec::new();
    for (entity, old_t) in originals.drain() {
        if let Some(new_t) = current(entity) {
            if old_t != new_t {
                changes.push((entity, old_t, new_t));
            }
        }
    }
    changes
}

/// A click or a drag on the viewport that the gizmos did not take (`free`): a click asks for a pick,
/// a drag draws a selection box, and its release asks for the entities inside it.
fn rubber_band(ui: &egui::Ui, response: &egui::Response, state: &mut EditorState, free: bool) {
    let (hover_pos, press_origin) = ui.input(|i| (i.pointer.hover_pos(), i.pointer.press_origin()));

    if free
        && (response.clicked_by(egui::PointerButton::Primary)
            || response.drag_started_by(egui::PointerButton::Primary))
    {
        tracing::debug!(ndc = ?state.mouse_ndc, "[SceneView] click or drag start — pick requested");
        state.do_raycast = true;
    }
    if free && response.dragged_by(egui::PointerButton::Primary) {
        if state.selection.rubber_band_start.is_none() {
            if let Some(pos) = press_origin {
                state.selection.rubber_band_start = Some(gizmo_math::Vec2::new(pos.x, pos.y));
            }
        }
        if let Some(pos) = hover_pos {
            state.selection.rubber_band_current = Some(gizmo_math::Vec2::new(pos.x, pos.y));
        }
    }

    if response.drag_stopped_by(egui::PointerButton::Primary) {
        if let (Some(start), Some(curr)) = (
            state.selection.rubber_band_start,
            state.selection.rubber_band_current,
        ) {
            let diff_x = (start.x - curr.x).abs();
            let diff_y = (start.y - curr.y).abs();
            if diff_x > 5.0 || diff_y > 5.0 {
                // Kutuyu onaylamak için event isteği bırak (studio_input'ta işlenecek)
                state.selection.rubber_band_request = Some((start, curr));
            }
        }
        state.selection.rubber_band_start = None;
        state.selection.rubber_band_current = None;
    }

    if let (Some(start), Some(curr)) = (
        state.selection.rubber_band_start,
        state.selection.rubber_band_current,
    ) {
        let rect =
            egui::Rect::from_two_pos(egui::pos2(start.x, start.y), egui::pos2(curr.x, curr.y));
        ui.painter().rect(
            rect,
            0,
            egui::Color32::from_white_alpha(30),
            egui::Stroke::new(1.0_f32, egui::Color32::WHITE),
            egui::StrokeKind::Inside,
        );
    }
}

/// Is snapping on for this drag?
///
/// Ctrl **inverts** the preference rather than forcing snapping on: with snapping off it is the
/// hold-to-snap key, and with snapping on it is hold-to-snap-*off*, which is the behaviour every
/// other editor has and the reason this is an XOR and not an OR. It was written inline as `^`,
/// where a reader cannot tell an intended inversion from a typo'd `||`, and where nothing checked
/// the second row of the table.
#[inline]
pub(crate) fn snap_active(pref_enabled: bool, ctrl_held: bool) -> bool {
    pref_enabled ^ ctrl_held
}

/// The prototype's two viewport overlays: a row of state chips at the top, and a RENDER STATS
/// table at the bottom.
///
/// # Why these are two different things
///
/// The chips say what mode you are in — they are the viewport's half of the tool row, and they
/// answer "if I drag now, what happens?". The stats table says what the frame cost. The old overlay
/// mixed both into one translucent box of emoji lines, which meant the answer to "am I in local or
/// global space?" was sitting underneath the frame rate.
///
/// Every number here is measured. `RenderStats` is published by the render pipeline from the batch
/// list it is about to draw, and the frame time comes from `FrameProfiler`. The prototype also
/// shows VRAM; nothing in this engine measures it, so that row is absent rather than plausible.
fn draw_viewport_overlays(ui: &egui::Ui, world: &World, state: &EditorState, rect: egui::Rect) {
    use crate::theme::palette::*;

    let painter = ui.painter();
    let pad = 8.0;

    // ── Chips, top-left ──────────────────────────────────────────────────────────────────────
    let camera_label = {
        let cameras = world.query::<&gizmo_renderer::components::Camera>();
        let fov = world
            .iter_alive_entities()
            .into_iter()
            .find_map(|e| cameras.get(e).map(|c| c.fov))
            .unwrap_or(std::f32::consts::FRAC_PI_3);
        // 35 mm equivalent, which is how the prototype labels it: a 36 mm-wide frame subtends
        // `fov`, so the focal length is half the width over the tangent of the half angle.
        let mm = 18.0 / (fov * 0.5).tan();
        format!("Perspective · {mm:.0}mm")
    };
    let mode_label = format!(
        "{} · {}",
        match state.gizmo_mode {
            crate::editor_state::GizmoMode::Select => "Select",
            crate::editor_state::GizmoMode::Translate => "Move",
            crate::editor_state::GizmoMode::Rotate => "Rotate",
            crate::editor_state::GizmoMode::Scale => "Scale",
        },
        if state.gizmo_local_space {
            "Local"
        } else {
            "Global"
        }
    );
    let snap_label = format!("Snap {:.2} m", state.prefs.snap_translate);

    let mut x = rect.left() + pad;
    for (text, accented) in [
        (camera_label, false),
        (mode_label, false),
        (snap_label, state.prefs.snap_enabled),
    ] {
        let galley = painter.layout_no_wrap(text, egui::FontId::proportional(11.0), TEXT_BRIGHT);
        let size = egui::vec2(galley.size().x + 16.0, 21.0);
        let chip = egui::Rect::from_min_size(egui::pos2(x, rect.top() + pad), size);
        painter.rect_filled(chip, 0.0, if accented { ACCENT_DEEP } else { CHROME });
        painter.rect_stroke(
            chip,
            0.0,
            egui::Stroke::new(1.0_f32, if accented { ACCENT } else { BORDER }),
            egui::StrokeKind::Inside,
        );
        painter.galley(
            egui::pos2(chip.left() + 8.0, chip.center().y - galley.size().y * 0.5),
            galley,
            TEXT_BRIGHT,
        );
        x += size.x + 6.0;
    }

    // ── RENDER STATS, bottom-left ────────────────────────────────────────────────────────────
    let stats = world
        .get_resource::<gizmo_renderer::components::RenderStats>()
        .map(|s| *s)
        .unwrap_or_default();
    let frame_ms = world
        .get_resource::<gizmo_core::FrameProfiler>()
        .map(|p| p.avg_frame_ms(30))
        .unwrap_or(0.0);
    let entities = world.iter_alive_entities().len();

    let mut rows: Vec<(&str, String)> = vec![
        ("frame", format!("{frame_ms:.2} ms")),
        ("draw calls", stats.draw_calls.to_string()),
        ("tris", format_thousands(stats.triangles)),
        ("instances", stats.instances.to_string()),
        ("shadow passes", stats.shadow_passes.to_string()),
        ("shadow instances", stats.shadow_instances.to_string()),
        ("entities", entities.to_string()),
    ];
    // The prototype's `vram` row, present only when the backend actually reports allocations.
    // Labelled "gpu mem" rather than "vram": this is what wgpu has sub-allocated for this process,
    // not the card's total usage, and the shorter word would claim the larger thing.
    if let Some(bytes) = stats.gpu_allocated_bytes {
        rows.push(("gpu mem", crate::theme::format_memory(bytes)));
    }

    const ROW: f32 = 16.0;
    const HEADER: f32 = 20.0;
    let width = 200.0_f32.min(rect.width() - pad * 2.0);
    let height = HEADER + rows.len() as f32 * ROW + 6.0;
    let panel = egui::Rect::from_min_size(
        egui::pos2(rect.left() + pad, rect.bottom() - pad - height),
        egui::vec2(width, height),
    );
    if panel.width() < 80.0 || panel.top() < rect.top() {
        return; // too small a viewport to be worth covering
    }
    painter.rect_filled(panel, 0.0, CHROME);
    painter.rect_stroke(
        panel,
        0.0,
        egui::Stroke::new(1.0_f32, BORDER),
        egui::StrokeKind::Inside,
    );
    painter.text(
        egui::pos2(panel.left() + 8.0, panel.top() + 5.0),
        egui::Align2::LEFT_TOP,
        "RENDER STATS",
        egui::FontId::proportional(10.0),
        TEXT_MUTED,
    );
    painter.line_segment(
        [
            egui::pos2(panel.left(), panel.top() + HEADER),
            egui::pos2(panel.right(), panel.top() + HEADER),
        ],
        egui::Stroke::new(1.0_f32, BORDER),
    );
    for (i, (label, value)) in rows.iter().enumerate() {
        let y = panel.top() + HEADER + 3.0 + i as f32 * ROW;
        painter.text(
            egui::pos2(panel.left() + 8.0, y),
            egui::Align2::LEFT_TOP,
            *label,
            egui::FontId::proportional(11.0),
            TEXT_DIM,
        );
        painter.text(
            egui::pos2(panel.right() - 8.0, y),
            egui::Align2::RIGHT_TOP,
            value,
            egui::FontId::proportional(11.0),
            TEXT_BRIGHT,
        );
    }
}

/// Arm length of the axis gizmo, centre to handle centre.
const AXIS_ARM: f32 = 26.0;
/// Radius of an axis handle.
const AXIS_HANDLE: f32 = 7.0;
/// Half-width of the whole widget: the arm, its handle, and a little air.
const AXIS_HALF: f32 = AXIS_ARM + AXIS_HANDLE + 4.0;

/// One drawable end of a world axis, already projected into the widget.
struct AxisHandle {
    /// Where the camera should end up looking if this handle is clicked.
    look_dir: gizmo_math::Vec3,
    centre: egui::Pos2,
    /// View-space z of the axis direction. The view matrix is right-handed and the camera looks
    /// down its own -Z, so a **larger** z means the axis points more towards the viewer.
    depth: f32,
    color: egui::Color32,
    label: &'static str,
    positive: bool,
}

/// The six axis ends, projected through `view` and sorted **back to front** — so drawing them in
/// order gives the right occlusion, and walking the slice backwards gives the right hit test.
///
/// Split out from the drawing because every decision in it is a sign that fails silently: a
/// forgotten y-flip puts +Y at the bottom, a flipped depth hides the near handle behind the far
/// one, and negating the wrong vector sends the camera to the far side of the scene.
fn axis_handles(view: gizmo_math::Mat4, centre: egui::Pos2) -> Vec<AxisHandle> {
    let visuals = transform_gizmo_egui::GizmoVisuals::default();
    let mut handles = Vec::with_capacity(6);
    for (axis, label, color) in [
        (gizmo_math::Vec3::X, "X", visuals.x_color),
        (gizmo_math::Vec3::Y, "Y", visuals.y_color),
        (gizmo_math::Vec3::Z, "Z", visuals.z_color),
    ] {
        for sign in [1.0_f32, -1.0] {
            let world = axis * sign;
            let v = view.transform_vector3(world);
            handles.push(AxisHandle {
                // Clicking the near end of an axis means standing on that side, so the camera
                // looks back along it.
                look_dir: -world,
                // View-space +Y is up and screen +y is down, hence the flip on y only.
                centre: centre + egui::vec2(v.x * AXIS_ARM, -v.y * AXIS_ARM),
                depth: v.z,
                color,
                label,
                positive: sign > 0.0,
            });
        }
    }
    handles.sort_by(|a, b| a.depth.total_cmp(&b.depth));
    handles
}

/// The prototype's viewport axis gizmo, top-right corner.
///
/// # Why it is drawn from the view matrix
///
/// The three world axes are pushed through `state.camera.view` — the same matrix the renderer drew
/// the frame with — rather than rebuilt from yaw/pitch. So it cannot disagree with what is on
/// screen: if the corner says +Z points left, +Z points left. Nothing here needs to know the
/// camera's Euler convention, which is exactly the thing that gets a sign wrong.
///
/// # Why these three colours
///
/// They are read off `GizmoVisuals::default()` — the live colours of the transform handles in the
/// middle of the viewport. Hardcoding a red/green/blue triple here would have made the editor claim
/// X is red in one corner and pink in the middle of the same frame.
///
/// # Interaction
///
/// A click on a handle asks for a *direction*, not a camera placement: the camera keeps its
/// distance and its pivot, and only turns. The near end (`+X`) is the side you end up standing on,
/// so clicking it looks along `-X`, the way every editor's view cube behaves.
///
/// Returns `true` while the pointer belongs to this widget, so the caller can keep the same click
/// from also falling through to selection or a rubber band.
fn draw_axis_gizmo(
    ui: &egui::Ui,
    state: &mut EditorState,
    rect: egui::Rect,
    primary_clicked: bool,
) -> bool {
    use crate::theme::palette::*;

    let Some(view) = state.camera.view else {
        return false; // no camera measured yet — draw nothing rather than a plausible cube
    };
    if rect.width() < AXIS_HALF * 4.0 || rect.height() < AXIS_HALF * 4.0 {
        return false; // too small a viewport to spend a corner on
    }

    let centre = egui::pos2(rect.right() - 8.0 - AXIS_HALF, rect.top() + 8.0 + AXIS_HALF);
    let handles = axis_handles(view, centre);

    let (hover_pos, press_origin) = ui.input(|i| (i.pointer.hover_pos(), i.pointer.press_origin()));

    // Front-most handle wins the hover: the draw order is back-to-front, so the hit test walks it
    // backwards. Without this, an axis hidden behind another would still take the click.
    let hovered = hover_pos.and_then(|p| {
        handles
            .iter()
            .rposition(|h| h.centre.distance(p) <= AXIS_HANDLE + 2.0)
    });

    let painter = ui.painter();
    painter.circle_filled(centre, AXIS_HALF, CHROME.gamma_multiply(0.55));
    painter.circle_stroke(centre, AXIS_HALF, egui::Stroke::new(1.0_f32, BORDER));

    for (i, h) in handles.iter().enumerate() {
        let hot = hovered == Some(i);
        if h.positive {
            // Only the positive ends get a stem. Six spokes would be a wheel, not an axis triad.
            painter.line_segment(
                [centre, h.centre],
                egui::Stroke::new(2.0_f32, h.color.gamma_multiply(if hot { 1.0 } else { 0.8 })),
            );
            painter.circle_filled(h.centre, AXIS_HANDLE, h.color);
            painter.text(
                h.centre,
                egui::Align2::CENTER_CENTER,
                h.label,
                egui::FontId::proportional(9.0),
                VOID,
            );
        } else {
            // Hollow, the way every view cube marks the far end: same hue, no fill, and the letter
            // only while hovered — otherwise six letters compete in a 74 px circle.
            painter.circle_filled(h.centre, AXIS_HANDLE, VOID.gamma_multiply(0.75));
            painter.circle_stroke(
                h.centre,
                AXIS_HANDLE,
                egui::Stroke::new(1.5_f32, h.color.gamma_multiply(if hot { 1.0 } else { 0.7 })),
            );
            if hot {
                painter.text(
                    h.centre,
                    egui::Align2::CENTER_CENTER,
                    h.label,
                    egui::FontId::proportional(9.0),
                    h.color,
                );
            }
        }
        if hot {
            painter.circle_stroke(
                h.centre,
                AXIS_HANDLE + 2.5,
                egui::Stroke::new(1.0_f32, TEXT_BRIGHT),
            );
        }
    }

    if let Some(i) = hovered {
        if primary_clicked {
            state.camera.view_request = Some(handles[i].look_dir);
        }
    }

    // The widget owns its whole disc for the duration of a press, not just the frames where a
    // handle is under the cursor: a press that starts here and drags off must not leave a rubber
    // band behind it.
    hovered.is_some() || press_origin.is_some_and(|p| p.distance(centre) <= AXIS_HALF)
}

/// `30588` → `30,588`, the way the prototype prints its triangle count.
fn format_thousands(n: u32) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod focus_tests {
    use super::*;

    /// F focuses on the selection's centre in the world: a child's `Transform` is local, so its
    /// world position is its `GlobalTransform`'s. It went to the primary's local position.
    #[test]
    fn the_focus_is_the_selections_centre_in_the_world() {
        use gizmo_math::{Mat4, Vec3};
        use gizmo_physics_core::{components::GlobalTransform, Transform};
        let mut world = World::new();
        let child = world.spawn();
        world.add_component(child, Transform::new(Vec3::new(0.0, 1.0, 0.0)));
        world.add_component(
            child,
            GlobalTransform {
                matrix: Mat4::from_translation(Vec3::new(10.0, 1.0, 0.0)),
            },
        );
        let root = world.spawn();
        world.add_component(root, Transform::new(Vec3::new(0.0, 1.0, 4.0)));
        let mut state = EditorState::default();
        state.select_exclusive(child);
        assert_eq!(
            selection_center(&world, &state),
            Some(Vec3::new(10.0, 1.0, 0.0))
        );
        state.toggle_selection(root);
        assert_eq!(
            selection_center(&world, &state),
            Some(Vec3::new(5.0, 1.0, 2.0)),
            "the mean of both"
        );
        state.clear_selection();
        assert_eq!(selection_center(&world, &state), None);
    }
}

#[cfg(test)]
mod axis_gizmo_tests {
    use super::{axis_handles, AXIS_ARM};

    /// A camera at the origin looking down world -Z with +Y up — the plainest view there is, and
    /// the one where every projected axis has an answer you can name without doing any arithmetic.
    fn plain_view() -> gizmo_math::Mat4 {
        gizmo_math::Mat4::look_at_rh(
            gizmo_math::Vec3::ZERO,
            gizmo_math::Vec3::NEG_Z,
            gizmo_math::Vec3::Y,
        )
    }

    fn handle(view: gizmo_math::Mat4, label: &str, positive: bool) -> super::AxisHandle {
        let centre = egui::pos2(100.0, 100.0);
        axis_handles(view, centre)
            .into_iter()
            .find(|h| h.label == label && h.positive == positive)
            .expect("all six ends are always produced")
    }

    /// Screen y grows downward and view-space y grows upward. Getting this wrong draws a gizmo
    /// that is upside down but otherwise entirely plausible.
    #[test]
    fn up_is_up_and_right_is_right() {
        let v = plain_view();
        let centre = egui::pos2(100.0, 100.0);

        let up = handle(v, "Y", true);
        assert!(
            up.centre.y < centre.y - AXIS_ARM * 0.9,
            "+Y must be drawn ABOVE the centre, got {:?}",
            up.centre
        );
        let right = handle(v, "X", true);
        assert!(
            right.centre.x > centre.x + AXIS_ARM * 0.9,
            "+X must be drawn to the RIGHT for a camera looking down -Z, got {:?}",
            right.centre
        );
    }

    /// The view matrix is right-handed and the camera looks down its own -Z, so an axis pointing
    /// at the viewer has a POSITIVE view-space z. Flip this and the far handles paint over the
    /// near ones, and the hit test hands clicks to the axis you cannot see.
    #[test]
    fn the_axis_pointing_at_the_viewer_is_the_front_most() {
        let v = plain_view();
        let towards_viewer = handle(v, "Z", true); // world +Z, i.e. behind this camera
        let away = handle(v, "Z", false);
        assert!(
            towards_viewer.depth > away.depth,
            "+Z points at a camera that looks down -Z: {} should exceed {}",
            towards_viewer.depth,
            away.depth
        );

        let sorted = axis_handles(v, egui::pos2(100.0, 100.0));
        assert_eq!(
            sorted.last().map(|h| (h.label, h.positive)),
            Some(("Z", true)),
            "back-to-front order must end on the handle nearest the viewer"
        );
    }

    /// Clicking the near end of an axis puts the camera on that side, which means looking back
    /// along it. Dropping the negation aims the camera away from the scene — at nothing.
    #[test]
    fn a_handle_looks_back_along_its_own_axis() {
        let v = plain_view();
        for (label, positive, expected) in [
            ("X", true, gizmo_math::Vec3::NEG_X),
            ("X", false, gizmo_math::Vec3::X),
            ("Y", true, gizmo_math::Vec3::NEG_Y),
            ("Z", true, gizmo_math::Vec3::NEG_Z),
        ] {
            let h = handle(v, label, positive);
            assert!(
                (h.look_dir - expected).length() < 1e-6,
                "the {label} handle (positive={positive}) must look along {expected}, got {}",
                h.look_dir
            );
        }
    }

    /// Where the camera *is* must not move the widget. The axes are directions, so only the view
    /// matrix's rotation may touch them; if the eye position leaked in — a `transform_point3` where
    /// a `transform_vector3` belongs — the whole triad slides off into the corner of the screen.
    ///
    /// Measured as: the handle's offset and its depth are two legs of a unit vector. On screen the
    /// offset alone is shorter than the arm (an axis pointing away from you is drawn short, which
    /// is the foreshortening that makes the widget readable), so the arm circle is a bound, not an
    /// equality — the length that stays fixed is the 3D one.
    #[test]
    fn the_camera_position_does_not_move_the_widget() {
        // Two cameras with the same orientation, parked a long way apart.
        let near = gizmo_math::Mat4::look_at_rh(
            gizmo_math::Vec3::new(0.0, 0.0, 5.0),
            gizmo_math::Vec3::ZERO,
            gizmo_math::Vec3::Y,
        );
        let far = gizmo_math::Mat4::look_at_rh(
            gizmo_math::Vec3::new(0.0, 0.0, 900.0),
            gizmo_math::Vec3::new(0.0, 0.0, 895.0),
            gizmo_math::Vec3::Y,
        );
        let centre = egui::pos2(100.0, 100.0);
        let a = axis_handles(near, centre);
        let b = axis_handles(far, centre);
        for (ha, hb) in a.iter().zip(b.iter()) {
            assert!(
                ha.centre.distance(hb.centre) < 1e-3,
                "{}{} moved with the camera: {:?} vs {:?}",
                if ha.positive { "+" } else { "-" },
                ha.label,
                ha.centre,
                hb.centre
            );
            let offset = ha.centre - centre;
            let len3 =
                ((offset.x / AXIS_ARM).powi(2) + (offset.y / AXIS_ARM).powi(2) + ha.depth.powi(2))
                    .sqrt();
            assert!(
                (len3 - 1.0).abs() < 1e-4,
                "a projected unit axis must stay unit length, got {len3}"
            );
            assert!(
                offset.length() <= AXIS_ARM + 1e-4,
                "no handle may be drawn outside the arm circle"
            );
        }
    }

    /// The three colours must be the ones the transform handles in the middle of the viewport are
    /// drawn with. A local red/green/blue triple would have the editor calling X two colours in
    /// one frame.
    #[test]
    fn the_colours_come_from_the_transform_gizmo() {
        let visuals = transform_gizmo_egui::GizmoVisuals::default();
        let v = plain_view();
        assert_eq!(handle(v, "X", true).color, visuals.x_color);
        assert_eq!(handle(v, "Y", true).color, visuals.y_color);
        assert_eq!(handle(v, "Z", true).color, visuals.z_color);
        // ...and both ends of an axis share it.
        assert_eq!(handle(v, "X", false).color, visuals.x_color);
    }
}

#[cfg(test)]
mod snap_tests {
    /// Source with its comments removed.
    ///
    /// A positive `contains` over raw source is satisfied by a **comment**, and every assertion that
    /// uses one exists because a line was deleted or made inert — the two states a comment cannot tell
    /// apart. Audited 2026-08-18 by commenting the guarded line out: four such tests across the
    /// workspace stayed green, this one among them.
    ///
    /// `//` preceded by `:` is left alone so a `https://` inside a string is not mistaken for the
    /// start of a comment. A trailing comment that *contains* the pattern is cut, which is the point.
    fn code_only(src: &str) -> String {
        src.lines()
            .map(|line| {
                let mut end = line.len();
                let bytes = line.as_bytes();
                let mut i = 0;
                while i + 1 < bytes.len() {
                    if bytes[i] == b'/' && bytes[i + 1] == b'/' && (i == 0 || bytes[i - 1] != b':')
                    {
                        end = i;
                        break;
                    }
                    i += 1;
                }
                &line[..end]
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    use super::snap_active;

    #[test]
    fn ctrl_inverts_the_preference_in_both_directions() {
        assert!(!snap_active(false, false), "off by default");
        assert!(
            snap_active(false, true),
            "Ctrl is hold-to-snap when the preference is off"
        );
        assert!(snap_active(true, false), "on by preference");
        assert!(
            !snap_active(true, true),
            "Ctrl must SUSPEND snapping when the preference is on — an OR here would make the \
             key do nothing half the time, and nothing would notice"
        );
    }

    /// The gate the three snap settings sit behind.
    ///
    /// `transform-gizmo` reads `snap_distance`, `snap_angle` and `snap_scale` only inside
    /// `if config.snapping` (subgizmo/{translation,rotation,scale}.rs). That field was never
    /// assigned, so `..Default::default()` supplied `false` and three preference sliders plus a
    /// Ctrl modifier were computed every frame and discarded. Nothing here can drive an egui drag,
    /// so this pins the one thing a test can see: that the field is still assigned.
    #[test]
    fn the_gizmo_config_still_assigns_snapping() {
        let src = include_str!("scene_view.rs");
        // Production code, and then with its comments cut. Both halves matter and the second was
        // missing: `snapping: snap_enabled,` commented out and replaced with `snapping: false`
        // left this test green, which is the exact defect it was written for — the field inert
        // while the line that used to set it survives as an explanation. Measured 2026-08-18.
        let code = code_only(src.split("#[cfg(test)]").next().unwrap_or(""));
        assert!(
            code.contains("snapping: snap_enabled"),
            "GizmoConfig must assign `snapping`, or the snap settings are silently inert again"
        );
        for field in ["snap_distance,", "snap_angle,", "snap_scale,"] {
            assert!(code.contains(field), "GizmoConfig no longer passes {field}");
        }
        assert!(
            code.contains("gizmo_size: state.prefs.gizmo_size"),
            "the gizmo size preference must reach GizmoVisuals"
        );
    }
}

#[cfg(test)]
mod fly_gate_tests {

    /// The editor's tool shortcuts and its camera-fly keys must not be the same ungated keys.
    ///
    /// `draw_editor` binds Q/W/E/R to Select/Translate/Rotate/Scale globally, and the studio's
    /// camera reads W/A/S/D/Q/E for free flight. Three of those letters are the same key, so with
    /// flight ungated there was no way to move the editor camera without silently changing the
    /// active tool — press W to fly forward and the gizmo became Translate.
    ///
    /// Both halves are read from source, because that is where the pairing lives: one binding is
    /// in this crate and the other is in `gizmo-studio`, and nothing at runtime brings them
    /// together to be asserted about. What the test pins is that the studio's flight **keys** are
    /// gated on `fly_active` — the right button held on the viewport, the same gesture that
    /// already gates looking.
    ///
    /// **The stick is deliberately outside that gate**, and the second pair of assertions is what
    /// says so. The gate exists because three *letters* are also tool shortcuts; a gamepad has no
    /// tool shortcuts, so asking a stick for the same gesture would be a restriction with nothing
    /// behind it. Zeroing only the key half and still running the blend is how both hold at once —
    /// which is also why the studio calls `blend_move_axis` rather than `Input::move_axis`.
    #[test]
    fn free_flight_is_gated_on_the_right_mouse_button() {
        let studio = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("crates/")
            .join("gizmo-studio/src/systems/camera.rs");
        let src = std::fs::read_to_string(&studio).expect("studio camera system");

        assert!(
            src.contains("let keys = if fly_active {"),
            "the studio's flight KEYS are no longer gated on fly_active, so W/E/Q move the camera \
             and change the tool at the same time again"
        );
        assert!(
            src.matches("if fly_active {").count() >= 2,
            "the vertical keys (Q/E) left the gate — they are two of the three letters that \
             collide with the tool shortcuts"
        );
        // …and that the blend itself is NOT under that gate. Checking only that the call exists
        // is not enough — measured: wrapping it in `if fly_active { … }` left a `contains` check
        // green, which is a guard that reads as covering the property and does not.
        let block = src
            .find("if !is_playing {")
            .expect("the movement block is gated on !is_playing");
        let call = src[block..]
            .find("blend_move_axis(")
            .expect("the studio still blends keys and stick");
        let before_the_call = &src[block..block + call];
        assert_eq!(
            before_the_call.matches("if fly_active {").count(),
            1,
            "the only `fly_active` gate before the blend must be the one zeroing the KEY half; a \
             second one means the stick was put back behind a gesture that exists for letters"
        );
        assert!(
            before_the_call.contains("let keys = if fly_active {"),
            "that one gate is no longer the key half"
        );
        assert!(
            src.contains("fly_active = es.camera.fly_active;"),
            "the flag is never read from EditorState, so the gate above is reading a constant"
        );

        // And the tool shortcuts this collides with are still on those letters.
        let editor = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/lib.rs"),
        )
        .expect("lib.rs");
        for key in ["Key::Q", "Key::W", "Key::E", "Key::R"] {
            assert!(
                editor.contains(key),
                "{key} is no longer a tool shortcut — if the bindings moved, this test's premise \
                 needs rewriting rather than deleting"
            );
        }
    }

    /// `fly_active` is the button being HELD, not a drag.
    ///
    /// `dragged_by` only becomes true once the pointer has moved past egui's click-versus-drag
    /// threshold, and holding the right button perfectly still while flying with WASD is the
    /// normal way to use this. Gating flight on the drag would have made the camera stutter to a
    /// stop whenever the mouse stopped moving.
    #[test]
    fn the_fly_gate_is_a_held_button_not_a_drag() {
        let src = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/scene_view.rs"),
        )
        .expect("scene_view.rs");
        let line = src
            .lines()
            .find(|l| l.contains("state.camera.fly_active ="))
            .expect("fly_active is assigned in the viewport");
        assert!(
            !line.contains("dragged_by"),
            "fly_active is derived from a drag, so flight stops whenever the mouse holds still: \
             {line}"
        );
    }
}

#[cfg(test)]
mod gizmo_undo_tests {
    use super::*;

    /// An entity on a reused id (generation 1) and its transform.
    fn world_with_a_reused_id() -> (World, gizmo_core::entity::Entity) {
        let mut world = World::new();
        let gone = world.spawn();
        world.despawn(gone);
        let cube = world.spawn();
        assert!(cube.generation() > 0, "the id was not reused");
        world.add_component(
            cube,
            gizmo_physics_core::Transform::new(gizmo_math::Vec3::ZERO),
        );
        (world, cube)
    }

    /// The drag's undo bookkeeping finds an entity on a reused id at the drag's end. It was keyed
    /// `Entity::new(id, 0)`, and the lookup at the end compares generations.
    #[test]
    fn a_drag_of_an_entity_on_a_reused_id_is_recorded() {
        let (mut world, cube) = world_with_a_reused_id();
        let read = |world: &World, e| {
            world
                .query::<&gizmo_physics_core::Transform>()
                .get(e)
                .copied()
        };
        let mut originals = std::collections::HashMap::new();
        remember_originals(&mut originals, &[cube], |e| read(&world, e));
        world
            .query_mut::<&mut gizmo_physics_core::Transform>()
            .get_mut(cube)
            .unwrap()
            .position
            .x = 2.0;
        let changes = changed_transforms(&mut originals, |e| read(&world, e));
        assert_eq!(changes.len(), 1, "the move was not recorded");
        assert_eq!(changes[0].0, cube);
        assert_eq!(changes[0].2.position.x, 2.0);
        assert!(originals.is_empty());
    }

    /// Drags the translate gizmo of the selection's primary along X, through the real panel: on the X
    /// arrow, which runs right from an entity at the viewport's centre.
    fn drag_along_x(world: &World, state: &mut EditorState) {
        state.gizmo_mode = crate::editor_state::GizmoMode::Translate;
        state.camera.view = Some(gizmo_math::Mat4::look_at_rh(
            gizmo_math::Vec3::new(0.0, 5.0, 10.0),
            gizmo_math::Vec3::ZERO,
            gizmo_math::Vec3::Y,
        ));
        state.camera.proj = Some(gizmo_math::Mat4::perspective_rh(
            0.8,
            640.0 / 480.0,
            0.1,
            100.0,
        ));
        let ctx = egui::Context::default();
        let primary = |x: f32, pressed| egui::Event::PointerButton {
            pos: egui::pos2(x, 240.0),
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        let moved = |x: f32| egui::Event::PointerMoved(egui::pos2(x, 240.0));
        for events in [
            vec![moved(360.0)],
            vec![moved(360.0)],
            vec![primary(360.0, true)],
            vec![moved(375.0)],
            vec![moved(390.0)],
            vec![primary(390.0, false)],
            vec![],
        ] {
            let output = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    let mut panel = ui.new_child(egui::UiBuilder::new().max_rect(
                        egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(640.0, 480.0)),
                    ));
                    ui_scene_view(&mut panel, world, state);
                },
            );
            output.drop_without_applying_deltas();
        }
    }

    /// A group dragged in the editor takes the rigid body in it along — a body's `Transform` is its
    /// world pose, so the hierarchy alone does not move it (docs/ENGINE.md §3 item 7) — and one undo
    /// puts both back.
    #[test]
    fn a_dragged_group_carries_its_body_and_one_undo_puts_both_back() {
        use gizmo_core::hierarchy::HierarchyExt;
        use gizmo_physics_core::Transform;
        let mut world = World::new();
        let group = world.spawn_bundle((Transform::new(gizmo_math::Vec3::ZERO),));
        let body = world.spawn_bundle((
            Transform::new(gizmo_math::Vec3::new(0.0, 2.0, 0.0)),
            gizmo_physics_rigid::components::RigidBody::new(1.0, true),
        ));
        world.add_child(group, body);
        let mut state = EditorState::default();
        state.select_exclusive(group);
        drag_along_x(&world, &mut state);
        let read = |world: &World, e| *world.get::<Transform>(e).unwrap();
        let (g, b) = (read(&world, group), read(&world, body));
        assert!(
            g.position.x > 0.1,
            "the gizmo did not move the group: {}",
            g.position
        );
        assert!(
            b.position
                .abs_diff_eq(gizmo_math::Vec3::new(g.position.x, 2.0, 0.0), 1e-4),
            "the body stayed behind: {}",
            b.position
        );
        state.history.undo(&mut world);
        assert_eq!(read(&world, group).position, gizmo_math::Vec3::ZERO);
        assert_eq!(
            read(&world, body).position,
            gizmo_math::Vec3::new(0.0, 2.0, 0.0),
            "the undo left the body where it was carried"
        );
    }

    /// The gizmo of a child stands where the child is drawn, not at its local position read as a
    /// world one, and the drag is written back local. This child is ten metres along a parent turned
    /// a quarter about Y — at the origin in the world, (0, 0, −10) in its `Transform`.
    #[test]
    fn a_childs_gizmo_stands_where_it_is_drawn() {
        use gizmo_core::hierarchy::HierarchyExt;
        use gizmo_physics_core::Transform;
        let mut world = World::new();
        let parent = world.spawn_bundle((Transform::new(gizmo_math::Vec3::new(10.0, 0.0, 0.0))
            .with_rotation(gizmo_math::Quat::from_rotation_y(
                std::f32::consts::FRAC_PI_2,
            )),));
        let child = world.spawn_bundle((Transform::new(gizmo_math::Vec3::new(0.0, 0.0, -10.0)),));
        world.add_child(parent, child);
        let mut state = EditorState::default();
        state.select_exclusive(child);
        drag_along_x(&world, &mut state);
        let t = *world.get::<Transform>(child).unwrap();
        // The world's +X is the parent's +Z: dragged along the world's X, the child's local Z grows.
        assert!(
            t.position.z > -9.9,
            "the gizmo was not on the child: {}",
            t.position
        );
        assert!(
            t.position.x.abs() < 1e-3 && t.position.y.abs() < 1e-3,
            "moved off the world's X: {}",
            t.position
        );
        assert!(
            t.rotation.abs_diff_eq(gizmo_math::Quat::IDENTITY, 1e-4),
            "a slide turned it: {:?}",
            t.rotation
        );
    }

    /// The whole path, through the real panel: the translate gizmo dragged along X, on an entity on a
    /// reused id, leaves the move in the history. Measured before the fix: the cube moved 0.59 m and
    /// `can_undo` was false.
    #[test]
    fn a_gizmo_drag_of_an_entity_on_a_reused_id_can_be_undone() {
        let (world, cube) = world_with_a_reused_id();
        let mut state = EditorState::default();
        state.select_exclusive(cube);
        state.gizmo_mode = crate::editor_state::GizmoMode::Translate;
        state.camera.view = Some(gizmo_math::Mat4::look_at_rh(
            gizmo_math::Vec3::new(0.0, 5.0, 10.0),
            gizmo_math::Vec3::ZERO,
            gizmo_math::Vec3::Y,
        ));
        state.camera.proj = Some(gizmo_math::Mat4::perspective_rh(
            0.8,
            640.0 / 480.0,
            0.1,
            100.0,
        ));
        let ctx = egui::Context::default();
        let primary = |x: f32, pressed| egui::Event::PointerButton {
            pos: egui::pos2(x, 240.0),
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        let moved = |x: f32| egui::Event::PointerMoved(egui::pos2(x, 240.0));
        // On the X arrow, which runs right from the cube at the viewport's centre.
        for events in [
            vec![moved(360.0)],
            vec![moved(360.0)],
            vec![primary(360.0, true)],
            vec![moved(375.0)],
            vec![moved(390.0)],
            vec![primary(390.0, false)],
            vec![],
        ] {
            let output = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    let mut panel = ui.new_child(egui::UiBuilder::new().max_rect(
                        egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(640.0, 480.0)),
                    ));
                    ui_scene_view(&mut panel, &world, &mut state);
                },
            );
            output.drop_without_applying_deltas();
        }
        let x = world
            .query::<&gizmo_physics_core::Transform>()
            .get(cube)
            .unwrap()
            .position
            .x;
        assert!(x > 0.1, "the gizmo did not move the cube: x = {x}");
        assert!(state.history.can_undo(), "the drag is not in the history");
    }
}
