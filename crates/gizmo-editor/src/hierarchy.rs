//! The scene hierarchy panel — shows the entity tree in the left panel.

use crate::editor_state::EditorState;
use crate::theme::palette::{
    ACCENT, ACCENT_LIGHT, BORDER_HOT, SURFACE, TEXT_BODY, TEXT_BRIGHT, TEXT_DIM, TEXT_MUTED,
};
use egui;
use gizmo_core::Entity;
use gizmo_core::{
    component::{Children, Parent},
    EntityName, World,
};

/// Draws the scene hierarchy tab.
pub fn ui_hierarchy(ui: &mut egui::Ui, world: &World, state: &mut EditorState) {
    // The prototype's panel header: the name in letterspaced caps, the live count beside it, and
    // the panel's own actions on the right. A count in the header is not decoration — it is the
    // one number you check before asking why something is missing.
    //
    // Which is why it has to be the number of rows this panel DREW. It used to be
    // `world.iter_alive_entities().len()` — the world's total, ignoring all three filters the list
    // applies (deleted, editor-chrome via the `krom` toggle, and the name filter) as well as
    // collapsed subtrees. With `krom` on, the default, the header read 11 over a list of 3. The one
    // number you check to find out why something is missing was itself the thing that went missing.
    //
    // So the space is reserved here and painted after the list, from the counter the row-drawing
    // code increments. No predicate is duplicated, so none can drift.
    let mut count_slot = None;
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new("H I E R A R C H Y")
                .size(10.0)
                .color(TEXT_MUTED),
        );
        // Wide enough for four digits; a scene big enough to overflow it has other problems.
        let (rect, _) = ui.allocate_exact_size(
            egui::vec2(28.0, ui.spacing().interact_size.y),
            egui::Sense::hover(),
        );
        count_slot = Some(rect);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.toggle_value(
                &mut state.hide_editor_entities,
                egui::RichText::new("krom").size(9.0),
            )
            .on_hover_text("Editörün kendi nesnelerini gizle");
        });
    });
    ui.separator();

    // Arama kutusu
    ui.horizontal(|ui| {
        ui.add(
            egui::TextEdit::singleline(&mut state.hierarchy_filter)
                .desired_width(f32::INFINITY)
                .hint_text("Filter entities…"),
        );
    });
    ui.separator();

    // Hierarchy ScrollArea'nın tamamını "Asset Drop" alanı olarak kabul edebilmek için arka planı değerlendireceğiz
    let bg_response = ui.interact(
        ui.available_rect_before_wrap(),
        ui.id().with("hierarchy_bg"),
        egui::Sense::click_and_drag(),
    );

    // Asset Drop Yakalama
    if let Some(dragged_path) = state.dragged_asset.clone() {
        let latest_pos = ui.input(|i| i.pointer.latest_pos());
        let in_hierarchy = latest_pos
            .map(|p| bg_response.rect.contains(p))
            .unwrap_or(false);

        if in_hierarchy {
            ui.painter().rect_stroke(
                bg_response.rect,
                2,
                egui::Stroke::new(2.0_f32, egui::Color32::from_rgb(100, 255, 100)),
                egui::StrokeKind::Inside,
            );
            if ui.input(|i| i.pointer.any_released()) {
                state.add_asset_to_scene(dragged_path, None);
                state.dragged_asset = None;
            }
        }
    }

    // Sağ tık menüsü — boşluğa tıklayınca
    bg_response.context_menu(|ui| {
        ui.menu_button("➕ Boş Obje", |ui| {
            if ui.button("📦 Boş Entity").clicked() {
                state.spawn_request = Some(crate::editor_state::SpawnKind::Empty);
                ui.close();
            }
            if ui.button("📂 Grup (Klasör)").clicked() {
                state.spawn_request = Some(crate::editor_state::SpawnKind::Group);
                ui.close();
            }
        });
        ui.menu_button("🔶 3D Primitif", |ui| {
            if ui.button("📦 Küp (Cube)").clicked() {
                state.spawn_request = Some(crate::editor_state::SpawnKind::Cube);
                ui.close();
            }
            if ui.button("🔴 Küre (Sphere)").clicked() {
                state.spawn_request = Some(crate::editor_state::SpawnKind::Sphere);
                ui.close();
            }
            if ui.button("▬ Düzlem (Plane)").clicked() {
                state.spawn_request = Some(crate::editor_state::SpawnKind::Plane);
                ui.close();
            }
            if ui.button("🔵 Silindir (Cylinder)").clicked() {
                state.spawn_request = Some(crate::editor_state::SpawnKind::Cylinder);
                ui.close();
            }
            if ui.button("💊 Kapsül (Capsule)").clicked() {
                state.spawn_request = Some(crate::editor_state::SpawnKind::Capsule);
                ui.close();
            }
        });
        ui.menu_button("💡 Işık & Kamera", |ui| {
            if ui.button("💡 Nokta Işığı (Point Light)").clicked() {
                state.spawn_request = Some(crate::editor_state::SpawnKind::PointLight);
                ui.close();
            }
            if ui.button("📷 Kamera (Camera)").clicked() {
                state.spawn_request = Some(crate::editor_state::SpawnKind::Camera);
                ui.close();
            }
        });
        ui.menu_button("✨ Efekt", |ui| {
            if ui.button("✨ Particle Emitter").clicked() {
                state.spawn_request = Some(crate::editor_state::SpawnKind::ParticleEmitter);
                ui.close();
            }
        });
        ui.separator();

        // Unparent yapabilmek için (Kök yapmak)
        if let Some(dragged) = ui.memory(|mem| {
            mem.data
                .get_temp::<gizmo_core::entity::Entity>(egui::Id::new("dragged_ent"))
        }) {
            if ui.button("🔗 Kökten Ayır (Unparent)").clicked() {
                state.unparent_request = Some(dragged);
                ui.memory_mut(|mem| {
                    mem.data
                        .remove::<gizmo_core::entity::Entity>(egui::Id::new("dragged_ent"))
                });
                ui.close();
            }
        }
    });

    // Entity listesini oluştur
    let listed = egui::ScrollArea::vertical()
        .show(ui, |ui| {
            let names = world.query::<&EntityName>();
            let editor_only_markers = world.query::<&gizmo_core::component::EditorOnly>();
            let parents = world.query::<&Parent>();
            let children_comp = world.query::<&Children>();
            let is_hidden_comp = world.query::<&gizmo_core::component::IsHidden>();
            let is_deleted_comp = world.query::<&gizmo_core::component::IsDeleted>();

            let filter_lower = state.hierarchy_filter.to_lowercase(); // Bir kez hesaplanır

            // Rows the list actually draws. The header's number is this, painted after the fact.
            let mut listed = 0_usize;
            // Shared by every root's descent, so an entity reachable from two roots is drawn once
            // and a `Children` cycle cannot exhaust the stack. See `draw_entity_node`.
            let mut visited: std::collections::HashSet<u32> = std::collections::HashSet::new();

            // ROOT entity'leri filtrele (Iter alive bazından cachelenir) O(N) tek geçiş
            let root_entities: Vec<gizmo_core::entity::Entity> = world
                .iter_alive_entities()
                .into_iter()
                .filter(|e| parents.get(*e).is_none() && is_deleted_comp.get(*e).is_none())
                .collect();

            // Root entity'leri çiz.
            //
            // The editor-chrome skip that used to sit here is gone, not moved: `draw_entity_node`
            // applies the identical rule to every node it is handed, root or child, so this copy could
            // only ever agree with it or drift from it. The two spellings even looked different — this
            // one passed `None` for an unnamed entity where the other passes `"Entity_<id>"` — and
            // `is_editor_only` reduces both to the marker alone, so they were the same test written
            // twice. Deleting it changed no test, which is what made it safe to delete.
            let view = HierarchyView {
                world,
                names: &names,
                children_comp: &children_comp,
                is_hidden_comp: &is_hidden_comp,
                is_deleted_comp: &is_deleted_comp,
                editor_only_markers: &editor_only_markers,
                filter_lower: &filter_lower,
            };
            for entity in root_entities {
                draw_entity_node(ui, &view, entity, state, &mut listed, &mut visited);
            }
            listed
        })
        .inner;

    // The header's number, painted now that the list has been drawn and has counted itself.
    if let Some(rect) = count_slot {
        ui.painter().text(
            rect.left_center(),
            egui::Align2::LEFT_CENTER,
            listed.to_string(),
            egui::FontId::proportional(10.0),
            TEXT_DIM,
        );
    }

    // No total at the bottom: the header carries the count, and two of the same number in one
    // panel invites the reader to work out why they differ.
}

/// What every node of one hierarchy draw reads: the world, its component views, the name filter
/// (lowercased once).
#[derive(Clone, Copy)]
struct HierarchyView<'a> {
    world: &'a World,
    names: &'a gizmo_core::Query<'a, &'a EntityName>,
    children_comp: &'a gizmo_core::Query<'a, &'a Children>,
    is_hidden_comp: &'a gizmo_core::Query<'a, &'a gizmo_core::component::IsHidden>,
    is_deleted_comp: &'a gizmo_core::Query<'a, &'a gizmo_core::component::IsDeleted>,
    editor_only_markers: &'a gizmo_core::Query<'a, &'a gizmo_core::component::EditorOnly>,
    filter_lower: &'a str,
}

/// One row of the list: its entity, and what the row shows about it.
#[derive(Clone, Copy)]
struct Row<'a> {
    entity: gizmo_core::entity::Entity,
    entity_name: &'a String,
    is_selected: bool,
    has_children: bool,
    is_hidden: bool,
}

/// Draws a single entity node, recursively
fn draw_entity_node(
    ui: &mut egui::Ui,
    view: &HierarchyView,
    entity: gizmo_core::entity::Entity,
    state: &mut EditorState,
    listed: &mut usize,
    // Ids this draw has already descended into — the cycle guard.
    //
    // Unlike the five ITERATIVE walks this defect was found alongside — three index-cursor
    // queues in `gizmo-studio`, two `stack.pop()` walks in the per-frame systems — this one
    // RECURSES, so a `Children` loop does not hang it: it ends the process outright, with no
    // unwind and no chance to save. (Calling those five breadth-first was wrong twice over:
    // two of them pop before they push, which is depth-first, and on a simple cycle their
    // stack never grows at all.)
    //
    // It does NOT end it by overflowing the stack, which is what this comment first said.
    // Measured 2026-08-31 with the guard below made inert and the process capped at 1 GB: it
    // was killed by the allocator without ever printing `has overflowed its stack`, because
    // egui allocates per recursion level — a fresh `CollapsingState` id stored in `ctx.memory`,
    // an indented `Ui`, the row's shapes — far faster than it consumes stack. The `gizmo-ui`
    // site, whose recursion is taffy's, IS the textbook case: run the same way it printed
    // `fatal runtime error: stack overflow, aborting` and died on SIGABRT. Two recursive
    // sites, two different deaths.
    //
    // `add_child` refuses to build a cycle, but
    // `Children` is an ordinary component that `add_component` writes directly and that scene
    // loading writes verbatim out of a file — and the editor is precisely where someone opens a
    // file they did not write. Unguarded until 2026-08-30.
    //
    // Threaded through the recursion rather than kept as a per-call local because the guard has
    // to span the whole descent; shared across roots, so an entity reachable from two of them is
    // drawn once rather than duplicated in the list.
    visited: &mut std::collections::HashSet<u32>,
) {
    let HierarchyView {
        names,
        children_comp,
        is_hidden_comp,
        is_deleted_comp,
        editor_only_markers,
        filter_lower,
        ..
    } = *view;
    // Already drawn on this pass — through another root, another parent, or the way back
    // round a cycle. Returning here is what bounds the recursion: `insert` answers false for an
    // id already in the set, and every descent below runs *after* this line.
    if !visited.insert(entity.id()) {
        return;
    }
    let entity_name = names
        .get(entity)
        .map(|n| n.0.clone())
        .unwrap_or_else(|| format!("Entity_{}", entity.id()));

    if state.hide_editor_entities
        && gizmo_core::component::is_editor_only(
            editor_only_markers.get(entity).is_some(),
            Some(entity_name.as_str()),
        )
    {
        return;
    }

    if is_deleted_comp.get(entity).is_some() {
        return;
    }

    // Filtre uygulaması
    if !filter_lower.is_empty() && !entity_name.to_lowercase().contains(filter_lower) {
        // Bu entity filtrede yoksa ama child'ları olabilir — onları kontrol et
        draw_children(ui, view, entity, state, listed, visited);
        return;
    }

    // Past every early return: this entity gets exactly one row, so this is the only place that
    // can count one. The header's number is this counter, which is why it cannot drift from the
    // list — there is no second copy of the rule to keep in step.
    *listed += 1;

    let is_selected = state.is_selected(entity);
    let has_children = children_comp
        .get(entity)
        .map(|c| !c.0.is_empty())
        .unwrap_or(false);

    let is_hidden = is_hidden_comp.get(entity).is_some();

    let row = Row {
        entity,
        entity_name: &entity_name,
        is_selected,
        has_children,
        is_hidden,
    };

    if has_children {
        // Katlanabilir ağaç düğümü — Toggle ve Label ayrı click alanı
        let id = ui.make_persistent_id(format!("entity_{}", entity.id()));
        let mut collapsing_state =
            egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, true);
        let is_open = collapsing_state.is_open();

        // Yatay satır: [▼ toggle] [seçilebilir label]
        let _header_res = ui.horizontal(|ui| {
            // Küçük üçgen toggle butonu (sadece bu alana tıklanınca aç/kapa)
            // Painted, not a glyph. egui's bundled font renders ▼/▶ as empty boxes at this size —
            // the same missing-glyph problem the toolbar icons had — and a disclosure control that
            // shows a blank square is worse than none.
            let (tri_rect, tri_resp) =
                ui.allocate_exact_size(egui::vec2(14.0, 14.0), egui::Sense::click());
            {
                let c = tri_rect.center();
                let col = if tri_resp.hovered() {
                    TEXT_BRIGHT
                } else {
                    TEXT_MUTED
                };
                let pts = if is_open {
                    // ▼
                    vec![
                        egui::pos2(c.x - 3.5, c.y - 2.0),
                        egui::pos2(c.x + 3.5, c.y - 2.0),
                        egui::pos2(c.x, c.y + 2.5),
                    ]
                } else {
                    // ▶
                    vec![
                        egui::pos2(c.x - 2.0, c.y - 3.5),
                        egui::pos2(c.x - 2.0, c.y + 3.5),
                        egui::pos2(c.x + 2.5, c.y),
                    ]
                };
                ui.painter()
                    .add(egui::Shape::convex_polygon(pts, col, egui::Stroke::NONE));
            }
            if tri_resp.clicked() {
                collapsing_state.toggle(ui);
            }
            // Seçilebilir label (ayrı click alanı — seçim burada)
            draw_row(ui, view, &row, state);
        });

        collapsing_state.store(ui.ctx());

        // Açıksa çocukları girintili çiz
        if is_open {
            ui.indent(id, |ui| {
                draw_children(ui, view, entity, state, listed, visited)
            });
        }
    } else {
        // Alt elemanı olmayan düz düğüm
        draw_row(ui, view, &row, state);
    }
}

/// Draws `entity`'s living children, each with its subtree.
fn draw_children(
    ui: &mut egui::Ui,
    view: &HierarchyView,
    entity: gizmo_core::entity::Entity,
    state: &mut EditorState,
    listed: &mut usize,
    visited: &mut std::collections::HashSet<u32>,
) {
    if let Some(children) = view.children_comp.get(entity) {
        for &child_id in &children.0 {
            if view.world.is_alive(child_id) {
                draw_entity_node(ui, view, child_id, state, listed, visited);
            }
        }
    }
}

/// One row: painted (`paint_row`), then the click that selects, the drag that reparents, and the
/// context menu.
fn draw_row(ui: &mut egui::Ui, view: &HierarchyView, row: &Row, state: &mut EditorState) {
    let Row {
        entity,
        entity_name,
        ..
    } = *row;
    let (rect, response) = paint_row(ui, view, row, state);

    // Tıklama — seçim
    if response.clicked() {
        state.log_info(&format!("Hiyerarşiden tıklandı: {}", entity_name));
        if ui.input(|i| i.modifiers.command) {
            state.toggle_selection(entity);
        } else {
            state.select_exclusive(entity);
        }
    }

    // --- Sürükle Bırak (Drag & Drop) --- aynı response üzerinden
    if response.drag_started() {
        ui.memory_mut(|m| m.data.insert_temp(egui::Id::new("dragged_ent"), entity));
    }

    if response.hovered() {
        if let Some(dragged) = ui.memory(|m| {
            m.data
                .get_temp::<gizmo_core::entity::Entity>(egui::Id::new("dragged_ent"))
        }) {
            // Vurgu rengi ile bırakılabilecek yeri göster
            ui.painter().rect_stroke(
                rect,
                2,
                egui::Stroke::new(1.0_f32, egui::Color32::YELLOW),
                egui::StrokeKind::Inside,
            );
            if ui.input(|i| i.pointer.any_released()) && dragged != entity {
                state.reparent_request = Some((dragged, entity));
                ui.memory_mut(|m| {
                    m.data
                        .remove::<gizmo_core::entity::Entity>(egui::Id::new("dragged_ent"))
                });
            }
        }
    }

    response.context_menu(|ui| row_context_menu(ui, row, state));
}

/// Paints one row — the selection fill, the type square, the visibility dot (which toggles on a
/// press), the component badges, the name — and returns its rect and response.
fn paint_row(
    ui: &mut egui::Ui,
    view: &HierarchyView,
    row: &Row,
    state: &mut EditorState,
) -> (egui::Rect, egui::Response) {
    let Row {
        entity,
        entity_name,
        is_selected,
        has_children,
        is_hidden,
    } = *row;
    let HierarchyView {
        world,
        is_deleted_comp,
        ..
    } = *view;
    // The prototype's row: an indent, a type square, the name, then the component badges
    // and a visibility dot pinned to the right edge.
    let _row_id = egui::Id::new("hierarchy_row").with(entity.id());
    let desired_size = egui::vec2(ui.available_width(), 19.0);
    let (rect, response) = ui.allocate_exact_size(desired_size, egui::Sense::click_and_drag());
    let painter = ui.painter();

    // Selection is a full-width accent fill, as in the prototype — not a tinted label. It is
    // the strongest thing on the panel because "which entity am I editing" is the question the
    // hierarchy exists to answer.
    if is_selected {
        painter.rect_filled(rect, 0.0, ACCENT);
    } else if response.hovered() {
        painter.rect_filled(rect, 0.0, SURFACE);
    }

    let dim = is_hidden || is_deleted_comp.get(entity).is_some();
    let name_color = if is_selected {
        TEXT_BRIGHT
    } else if dim {
        TEXT_DIM
    } else if has_children {
        TEXT_BRIGHT
    } else {
        TEXT_BODY
    };

    // The type square. A filled corner marks a group, mirroring the prototype's disclosure.
    let sq = egui::Rect::from_center_size(
        egui::pos2(rect.left() + 12.0, rect.center().y),
        egui::vec2(7.0, 7.0),
    );
    painter.rect_stroke(
        sq,
        0.0,
        egui::Stroke::new(1.0_f32, if is_selected { TEXT_BRIGHT } else { BORDER_HOT }),
        egui::StrokeKind::Inside,
    );
    if has_children {
        painter.rect_filled(
            sq.shrink(2.0),
            0.0,
            if is_selected { TEXT_BRIGHT } else { BORDER_HOT },
        );
    }

    let font = egui::FontId::proportional(11.0);
    let name_pos = egui::pos2(rect.left() + 22.0, rect.center().y);
    // Anchor the right-hand column to the CLIP rect, not to the row rect: inside a scroll
    // area the row is allocated the content width, which is wider than what is visible, so
    // anchoring to `rect.right()` pushes the dot and the badges out past the panel edge —
    // which is exactly where they went the first time.
    let right = rect.right().min(ui.clip_rect().right() - 4.0);

    // The visibility dot, clickable. It was buried in the context menu; the prototype puts it
    // on the row because it is the one per-entity action you take constantly.
    let dot_c = egui::pos2(right - 8.0, rect.center().y);
    let dot_color = if is_selected {
        TEXT_BRIGHT
    } else if is_hidden {
        TEXT_DIM
    } else {
        TEXT_MUTED
    };
    if is_hidden {
        painter.circle_stroke(dot_c, 3.5, egui::Stroke::new(1.0_f32, dot_color));
    } else {
        painter.circle_filled(dot_c, 3.0, dot_color);
    }
    let dot_hit = egui::Rect::from_center_size(dot_c, egui::vec2(16.0, 16.0));
    if ui.rect_contains_pointer(dot_hit) && ui.input(|i| i.pointer.primary_pressed()) {
        state.toggle_visibility_requests.push(entity);
    }

    // Component badges, derived from what the entity actually has rather than from its name.
    let badge_color = if is_selected {
        TEXT_BRIGHT
    } else {
        ACCENT_LIGHT
    };
    let mut badge_x = right - 20.0;
    for tag in entity_badges(world, entity).into_iter().rev() {
        let bg = painter.layout_no_wrap(
            tag.to_string(),
            egui::FontId::proportional(9.0),
            badge_color,
        );
        badge_x -= bg.size().x + 6.0;
        painter.galley(
            egui::pos2(badge_x, rect.center().y - bg.size().y * 0.5),
            bg,
            badge_color,
        );
    }

    // The name goes in LAST, clipped to whatever the badges left. Drawing it first is what put
    // "Directional Light" underneath its own `lit` tag: a long name in a 175 px panel runs
    // straight through the right-hand column.
    let name_max = (badge_x - 6.0 - name_pos.x).max(24.0);
    let mut job = egui::text::LayoutJob::single_section(
        entity_name.clone(),
        egui::TextFormat {
            font_id: font,
            color: name_color,
            ..Default::default()
        },
    );
    job.wrap = egui::text::TextWrapping {
        max_width: name_max,
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    let galley = painter.layout_job(job);
    painter.galley(
        egui::pos2(name_pos.x, name_pos.y - galley.size().y * 0.5),
        galley.clone(),
        name_color,
    );
    // Hidden entities are struck through, the way the prototype shows a disabled row — a
    // greyed name alone reads as "unimportant" rather than "not in the scene right now".
    if dim {
        painter.line_segment(
            [
                egui::pos2(name_pos.x, name_pos.y),
                egui::pos2(name_pos.x + galley.size().x, name_pos.y),
            ],
            egui::Stroke::new(1.0_f32, TEXT_DIM),
        );
    }
    (rect, response)
}

/// The row's context menu: visibility, duplicate and delete, children and groups, unparent, prefab.
fn row_context_menu(ui: &mut egui::Ui, row: &Row, state: &mut EditorState) {
    let Row {
        entity,
        entity_name,
        is_hidden,
        ..
    } = *row;
    // === GÖRÜNÜRLÜK ===
    let hide_text = if is_hidden {
        "👁 Görünür Yap (Göster)"
    } else {
        "🙈 Gizle (H)"
    };
    if ui.button(hide_text).clicked() {
        state.toggle_visibility_requests.push(entity);
        ui.close();
    }

    ui.separator();

    // === DÜZENLEME ===
    if ui.button("📑 Çoğalt (Ctrl+D)").clicked() {
        state.duplicate_requests.push(entity);
        ui.close();
    }

    if ui.button("🗑 Sil (Delete)").clicked() {
        state.despawn_requests.push(entity);
        ui.close();
    }

    ui.separator();

    // === HİYERARŞİ ===
    if ui.button("➕ Çocuk Entity Ekle").clicked() {
        // Boş child entity oluştur ve bu entity'nin altına bağla
        state.spawn_request = Some(crate::editor_state::SpawnKind::Empty);
        // spawn sonrası reparent yapılacak → spawn_request işlenirken
        // parent'ı ayarlamak için pending_child_parent kullanılacak
        state.pending_child_parent = Some(entity);
        ui.close();
    }

    // Dövüş oyunu kısayolları
    if ui.button("🥊 Hitbox Ekle (Çocuk)").clicked() {
        state.spawn_request = Some(crate::editor_state::SpawnKind::Empty);
        state.pending_child_parent = Some(entity);
        state.pending_child_components.push("Hitbox".to_string());
        ui.close();
    }

    if ui.button("🛡 Hurtbox Ekle (Çocuk)").clicked() {
        state.spawn_request = Some(crate::editor_state::SpawnKind::Empty);
        state.pending_child_parent = Some(entity);
        state.pending_child_components.push("Hurtbox".to_string());
        ui.close();
    }

    ui.separator();

    if ui.button("🔗 Kökten Ayır (Unparent)").clicked() {
        state.unparent_request = Some(entity);
        ui.close();
    }

    // Seçili birden fazla obje varsa gruplama butonu
    if state.selection.entities.len() > 1 && ui.button("📂 Seçilileri Grupla").clicked() {
        // Boş bir parent entity oluştur, sonra seçili objeleri ona bağla. The second
        // half is `pending_group_members`: without it this button spawned a stray
        // empty entity and left the selection untouched, which is what it did for as
        // long as it existed.
        state.pending_group_members = state.selection.entities.iter().copied().collect();
        state.spawn_request = Some(crate::editor_state::SpawnKind::Group);
        ui.close();
    }

    ui.separator();

    // === DIŞA AKTARMA ===
    if ui.button("💾 Prefab Olarak Kaydet").clicked() {
        // In the workspace's `prefabs` folder — `demo/assets/prefabs` by default, as before — not in
        // `demo/assets/prefabs` relative to wherever the studio runs, whatever project it has open.
        let path = std::path::Path::new(&state.assets.workspace_root)
            .join("prefabs")
            .join(crate::asset_browser::prefab_file_name(entity_name))
            .to_string_lossy()
            .into_owned();
        state.prefab_save_request = Some((entity, path));
        ui.close();
    }
}

/// The short component tags shown at the right edge of a hierarchy row.
///
/// Derived from the components an entity actually carries. The prototype shows tags like `lit` and
/// `rs`; inventing them from the entity's *name* — which is what the row icon used to do, matching
/// on the substrings "camera" and "light" — would make a crate called "lightbox" claim to be a
/// lamp. Capped at two: the column is 40 px wide and a row that spells out five components stops
/// being scannable, which is the only thing this column is for.
fn entity_badges(world: &World, id: Entity) -> Vec<&'static str> {
    let mut tags = Vec::new();
    if world
        .query::<&gizmo_renderer::components::Camera>()
        .get(id)
        .is_some()
    {
        tags.push("cam");
    }
    if world
        .query::<&gizmo_renderer::components::DirectionalLight>()
        .get(id)
        .is_some()
        || world
            .query::<&gizmo_renderer::components::PointLight>()
            .get(id)
            .is_some()
        || world
            .query::<&gizmo_renderer::components::SpotLight>()
            .get(id)
            .is_some()
        || world
            .query::<&gizmo_renderer::components::RectLight>()
            .get(id)
            .is_some()
    {
        tags.push("lit");
    }
    if world
        .query::<&gizmo_physics_rigid::components::RigidBody>()
        .get(id)
        .is_some()
    {
        tags.push("rb");
    }
    if world
        .query::<&gizmo_physics_core::Collider>()
        .get(id)
        .is_some()
    {
        tags.push("col");
    }
    tags.truncate(2);
    tags
}

#[cfg(test)]
mod hierarchy_count_tests {
    use super::*;

    /// The digits the header painted, read back out of the frame.
    ///
    /// Read from the shapes rather than from a return value on purpose: the number in the header is
    /// only worth anything if it is the number a person can see, and this is the same text egui
    /// hands the tessellator.
    fn header_number(world: &World, state: &mut EditorState) -> String {
        let ctx = egui::Context::default();
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let mut panel = ui.new_child(egui::UiBuilder::new().max_rect(
                egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(320.0, 900.0)),
            ));
            ui_hierarchy(&mut panel, world, state);
        });

        fn collect(shape: &egui::Shape, out: &mut Vec<String>) {
            match shape {
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| collect(s, out)),
                egui::Shape::Text(text) => out.push(text.galley.text().to_owned()),
                _ => {}
            }
        }
        let mut texts = Vec::new();
        output
            .shapes
            .iter()
            .for_each(|s| collect(&s.shape, &mut texts));
        output.drop_without_applying_deltas();

        // The header count is the only bare integer the panel paints; entity names are words and
        // the one other control is the `krom` toggle.
        texts
            .into_iter()
            .find(|t| !t.is_empty() && t.chars().all(|c| c.is_ascii_digit()))
            .unwrap_or_else(|| "<sayı yok>".to_string())
    }

    /// The header count must describe the list under it, not the world behind it.
    ///
    /// It was `world.iter_alive_entities().len()` — every living entity, including the editor's own
    /// furniture, which the `krom` toggle hides from the list by default. In a stock studio scene
    /// that read **11** above a list of **3**. The comment on the line called the count "the one
    /// number you check before asking why something is missing"; it was reporting the things that
    /// were missing as though they were there.
    #[test]
    fn the_header_counts_the_rows_the_panel_drew() {
        let mut world = World::new();
        // Three entities a user made, and two the editor made for itself. `is_editor_only` keys off
        // the `EditorOnly` marker or the name prefix, and the studio names its furniture this way.
        for name in ["Player", "Ground", "Lamp"] {
            let e = world.spawn();
            world.add_component(e, EntityName(name.to_string()));
        }
        for name in ["Editor Gizmo - Light", "Editor Grid"] {
            let e = world.spawn();
            world.add_component(e, EntityName(name.to_string()));
            world.add_component(e, gizmo_core::component::EditorOnly);
        }

        let mut state = EditorState {
            hide_editor_entities: true,
            ..Default::default()
        };
        assert_eq!(
            header_number(&world, &mut state),
            "3",
            "with the editor's own objects hidden the header must count the three rows on screen, \
             not the five entities in the world"
        );

        state.hide_editor_entities = false;
        assert_eq!(
            header_number(&world, &mut state),
            "5",
            "with the `krom` toggle off every entity is listed, so the count must rise to match"
        );
    }

    /// The name filter is part of "what the panel shows", so the count follows it too.
    #[test]
    fn the_header_follows_the_name_filter() {
        let mut world = World::new();
        for name in ["Player", "PlayerWeapon", "Ground"] {
            let e = world.spawn();
            world.add_component(e, EntityName(name.to_string()));
        }

        let mut state = EditorState {
            hide_editor_entities: true,
            hierarchy_filter: "player".to_string(),
            ..Default::default()
        };
        assert_eq!(
            header_number(&world, &mut state),
            "2",
            "the filter left two rows on screen; a header that still says 3 is telling the reader \
             their filter did not work"
        );
    }

    /// A `Children` cycle must not take the editor down with it.
    ///
    /// This walk RECURSES, so unlike the five ITERATIVE ones — three index-cursor queues in
    /// `gizmo-studio`, two `stack.pop()` (i.e. depth-first) walks in the per-frame systems — it
    /// does not hang on a cycle: it kills the process, with no unwind and no chance to save the
    /// scene. Which is also why this test needs no deadline harness: the pre-fix failure kills
    /// the test binary, and cargo reports that. Measured 2026-08-31, the death is the
    /// ALLOCATOR's rather than the stack's — see the note on the `visited` parameter.
    ///
    /// The cycle is built by writing `Children` directly, because that is how one actually
    /// arrives: `add_child` refuses to create one, but `SceneData::instantiate_entities` writes
    /// a file's parent edges verbatim with no cycle rejection — and the editor is exactly where
    /// somebody opens a file they did not write.
    #[test]
    fn a_children_cycle_does_not_blow_the_hierarchy_panels_stack() {
        use gizmo_core::component::Children;

        let mut world = World::new();
        let a = world.spawn();
        let b = world.spawn();
        let c = world.spawn();
        for (e, name) in [(a, "A"), (b, "B"), (c, "C")] {
            world.add_component(e, EntityName(name.to_string()));
        }
        // A → B → C → A. Written directly, bypassing `add_child`'s refusal.
        world.add_component(a, Children(vec![b]));
        world.add_component(b, Children(vec![c]));
        world.add_component(c, Children(vec![a]));
        // Only `a` is a root — B and C carry `Parent`, so the root query skips them and the
        // descent has to reach them through the cycle.
        world.add_component(b, gizmo_core::component::Parent(a));
        world.add_component(c, gizmo_core::component::Parent(b));

        let mut state = EditorState {
            hide_editor_entities: true,
            ..Default::default()
        };

        // Drawing at all is the assertion; the count is the evidence that it drew the right
        // thing rather than bailing out early.
        assert_eq!(
            header_number(&world, &mut state),
            "3",
            "each entity of the cycle must be drawn exactly once"
        );
    }
}
