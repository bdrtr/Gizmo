use super::key::RowKey;
use crate::editor_state::EditorState;
use egui;
use gizmo_core::World;
use gizmo_math::Vec4;
use gizmo_renderer::components::Material;

/// A colour in linear HDR — emission, ambient — which a colour picker would clamp to 1: a channel
/// at a time.
fn hdr_row(
    ui: &mut egui::Ui,
    key: RowKey<'_>,
    field: &str,
    label: &str,
    value: &mut gizmo_math::Vec3,
) {
    ui.horizontal_wrapped(|ui| {
        key.diamond(ui, field);
        ui.label(label);
        for (channel, v) in
            ["R", "G", "B"]
                .into_iter()
                .zip([&mut value.x, &mut value.y, &mut value.z])
        {
            ui.add(
                egui::DragValue::new(v)
                    .speed(0.01)
                    .range(0.0..=f32::MAX)
                    .prefix(channel),
            );
        }
    });
}

/// A colour that is a fraction of the light passing — a tint: picked.
fn tint_row(
    ui: &mut egui::Ui,
    key: RowKey<'_>,
    field: &str,
    label: &str,
    value: &mut gizmo_math::Vec3,
) {
    ui.horizontal_wrapped(|ui| {
        key.diamond(ui, field);
        ui.label(label);
        let mut rgb = value.to_array();
        if ui.color_edit_button_rgb(&mut rgb).changed() {
            *value = gizmo_math::Vec3::from_array(rgb);
        }
    });
}

/// One number on a slider.
fn slider(
    ui: &mut egui::Ui,
    key: RowKey<'_>,
    field: &str,
    label: &str,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    hint: &str,
) {
    ui.horizontal_wrapped(|ui| {
        key.diamond(ui, field);
        ui.label(label);
        super::key::fit_slider(ui);
        ui.add(egui::Slider::new(value, range)).on_hover_text(hint);
    });
}

/// The material rows: its shading mode, every factor it draws with, its blending, the texture slots
/// with their strengths and the UV transform — each animatable one with its ◆. (Emission, ambient,
/// anisotropy, the clear coat, subsurface, the alpha cutoff, reflectance, transmission, the volume's
/// thickness and tint, the specular tint and the UV transform had no rows until 2026-11-16: set in
/// code, saved in a scene, keyed in a clip — and nowhere in the editor.)
pub fn draw_material_section(
    ui: &mut egui::Ui,
    world: &World,
    entity_id: gizmo_core::entity::Entity,
    state: &mut EditorState,
) {
    let state = std::cell::RefCell::new(state);
    let key = RowKey {
        world,
        state: &state,
        entity: entity_id,
        component: "Material",
    };
    let maps_key = key.of("Material.maps");
    // SAFETY: editor UI runs single-threaded in the egui draw; no concurrent World access.
    let mut materials = unsafe { world.query_unchecked::<&mut Material>() };
    {
        if let Some(mut mat) = materials.get_mut(entity_id) {
            egui::CollapsingHeader::new(crate::theme::section_title("Material Properties"))
                .default_open(true)
                .show(ui, |ui| {
                    ui.group(|ui| {
                        // --- Material Type Dropdown ---
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new("Shader Mode:").strong());

                            let mut current_type = mat.material_type;
                            egui::ComboBox::from_id_salt(format!("mat_type_{}", entity_id.id()))
                                .selected_text(format!("{:?}", current_type))
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(&mut current_type, gizmo_renderer::components::MaterialType::Pbr, "PBR (Physically Based)");
                                    ui.selectable_value(&mut current_type, gizmo_renderer::components::MaterialType::Unlit, "Unlit (No Lighting)");
                                    ui.selectable_value(&mut current_type, gizmo_renderer::components::MaterialType::Water, "Water (Fluid Surface)");
                                    ui.selectable_value(&mut current_type, gizmo_renderer::components::MaterialType::Skybox, "Skybox (Procedural Sky)");
                                    // Boyalı arka plan: mesh'in kendi dokusu/vertex rengi, kameraya kilitli, derinlik yazmaz.
                                    ui.selectable_value(&mut current_type, gizmo_renderer::components::MaterialType::Backdrop, "Backdrop (Painted Sky/Panorama)");
                                    // Aynısı ama kameraya kilitsiz: seviyeye yerleştirilmiş uzak geometri.
                                    ui.selectable_value(&mut current_type, gizmo_renderer::components::MaterialType::BackdropPlaced, "Backdrop Placed (Stays In World)");
                                    ui.selectable_value(&mut current_type, gizmo_renderer::components::MaterialType::Grid, "Grid");
                                });
                            mat.material_type = current_type;
                        });

                        ui.separator();

                        // --- Albedo Color ---
                        ui.horizontal_wrapped(|ui| {
                            key.diamond(ui, "albedo");
                            ui.label("Base Color (Albedo):");
                            let mut color = [mat.albedo.x, mat.albedo.y, mat.albedo.z, mat.albedo.w];
                            if ui.color_edit_button_rgba_premultiplied(&mut color).changed() {
                                mat.albedo = Vec4::new(color[0], color[1], color[2], color[3]);
                                // Oto saydamlık kontrolü
                                if color[3] < 1.0 {
                                    mat.is_transparent = true;
                                }
                            }
                        });

                        ui.add_space(5.0);

                        // --- PBR Sliders ---
                        if mat.material_type == gizmo_renderer::components::MaterialType::Pbr {
                            ui.horizontal_wrapped(|ui| {
                                key.diamond(ui, "metallic");
                                ui.label("Metallic:");
                                super::key::fit_slider(ui);
                                ui.add(egui::Slider::new(&mut mat.metallic, 0.0..=1.0));
                            });

                            ui.horizontal_wrapped(|ui| {
                                key.diamond(ui, "roughness");
                                ui.label("Roughness:");
                                super::key::fit_slider(ui);
                                ui.add(egui::Slider::new(&mut mat.roughness, 0.0..=1.0));
                            });
                        }

                        // --- Light: what the surface gives off, and what lifts a baked one ---
                        hdr_row(ui, key, "emissive", "Emissive:", &mut mat.emissive);
                        hdr_row(ui, key, "ambient", "Ambient (BakedLit):", &mut mat.ambient);

                        // --- The rest of the surface model ---
                        let min_coat = gizmo_renderer::components::MIN_COAT_ROUGHNESS;
                        slider(ui, key, "anisotropy", "Anisotropy:", &mut mat.anisotropy, 0.0..=1.0, "Fırçalanmış metal, saç, plak: parlamanın bir yönde uzaması. 0 = yönsüz.");
                        slider(ui, key, "clear_coat", "Clear coat:", &mut mat.clear_coat, 0.0..=1.0, "Yüzeyin üstünde ikinci, daha pürüzsüz bir parlak katman — araba boyası, cila. 0 = yok.");
                        slider(ui, key, "clear_coat_roughness", "Coat roughness:", &mut mat.clear_coat_roughness, min_coat..=1.0, "O katmanın pürüzü: sert cilâdan aşınmış boyaya.");
                        slider(ui, key, "subsurface", "Subsurface:", &mut mat.subsurface, 0.0..=1.0, "Işığın yüzeyin içinden saçılması — deri, mum, yaprak. 0 = opak.");
                        slider(ui, key, "reflectance", "Reflectance:", &mut mat.reflectance, gizmo_renderer::components::MIN_REFLECTANCE..=0.2, "Metal olmayan bir yüzeyin dik bakıştaki yansıması (F0). Su 0.02, plastik 0.04, mücevher 0.1+.");
                        tint_row(ui, key, "specular_tint", "Specular tint:", &mut mat.specular_tint);
                        slider(ui, key, "alpha_cutoff", "Alpha cutoff:", &mut mat.alpha_cutoff, 0.0..=1.0, "Alfası bunun altındaki pikseller kesilir (yaprak, çit). 0 = kesme yok.");
                        slider(ui, key, "transmission", "Transmission:", &mut mat.transmission, 0.0..=1.0, "Arkasındaki görüntünün yüzeyden geçen kısmı — cam, su. 0 = geçirmez.");
                        slider(ui, key, "thickness", "Thickness (m):", &mut mat.thickness, 0.0..=2.0, "Işığın içinde aldığı yol: arkadaki görüntü bu kadar kırılır. 0 = ince cam.");
                        tint_row(ui, key, "attenuation_color", "Absorption tint:", &mut mat.attenuation_color);
                        slider(ui, key, "attenuation_distance", "Absorption distance (m):", &mut mat.attenuation_distance, 0.0..=20.0, "Işığın bu mesafede soğurma rengine indiği uzaklık. 0 = soğurma yok.");
                        slider(ui, key, "porosity", "Porosity:", &mut mat.porosity, 0.0..=1.0, "Yağmurun ne kadarının içine işlediği. 1 = asfalt, beton: ıslanınca koyulaşır, birikinti tutar. 0 = boya, cam, metal: koyulaşmaz, su üstünde boncuklanır.");

                        ui.separator();

                        // --- Render Flags ---
                        ui.horizontal(|ui| {
                            ui.checkbox(&mut mat.is_transparent, "Transparent").on_hover_text("Alpha blending etkinleştirir.");
                            ui.checkbox(&mut mat.is_double_sided, "Double Sided").on_hover_text("Backface culling'i kapatır.");
                        });
                        ui.horizontal(|ui| {
                            // `Material::on_top`: unlit bir malzemenin; açmak saydam da yapar (`with_on_top`).
                            let unlit = mat.material_type == gizmo_renderer::components::MaterialType::Unlit;
                            if ui
                                .add_enabled(unlit, egui::Checkbox::new(&mut mat.on_top, "On Top"))
                                .on_hover_text("Derinlik testi yok: önündeki her şeyin üstünde, en son çizilir — bir binanın içinden görünen zemin işareti. Yalnız Unlit malzemede.")
                                .changed()
                                && mat.on_top
                            {
                                mat.is_transparent = true;
                            }
                            // `Material::single_layer`: alfa ile karışan, ışıklı bir malzemenin.
                            let lit = mat.material_type == gizmo_renderer::components::MaterialType::Pbr;
                            ui.add_enabled(lit, egui::Checkbox::new(&mut mat.single_layer, "Single Layer"))
                                .on_hover_text("Saydam nesnenin yalnız en yakın katmanı görünür: içindekiler görünür, kendi arka yüzü öne karışmaz. Yalnız Pbr malzemede.");
                        });
                        ui.horizontal(|ui| {
                            // `Material::drawn_once`: derinlik ön geçişi olmadan, G-buffer'a bir kez.
                            // (üçüncü kutu yukarıdakilerin yanında dar bir denetçiye sığmıyordu)
                            let lit = mat.material_type == gizmo_renderer::components::MaterialType::Pbr;
                            ui.add_enabled(lit, egui::Checkbox::new(&mut mat.drawn_once, "Drawn Once"))
                                .on_hover_text("Derinlik ön geçişi yok: geometri bir kez çizilir. Milyonlarca küçük üçgende (bir molekül, bir nokta bulutu) daha hızlı; gölgelendirmesi pahalı, katman katman bir sahnede daha yavaş. Yalnız Pbr malzemede.");
                        });

                        // --- Blend Mode --- Alpha dışındaki her kip malzemeyi saydam yapar
                        // (`Material::with_blend_mode` ile aynı kural).
                        ui.horizontal(|ui| {
                            use gizmo_renderer::components::BlendMode;
                            ui.label("Blend:");
                            let mut mode = mat.blend_mode;
                            egui::ComboBox::from_id_salt(format!("mat_blend_{}", entity_id.id()))
                                .selected_text(format!("{mode:?}"))
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(&mut mode, BlendMode::Alpha, "Alpha");
                                    ui.selectable_value(&mut mode, BlendMode::Additive, "Additive (ateş, parıltı)");
                                    ui.selectable_value(&mut mode, BlendMode::Multiply, "Multiply (renkli cam, leke)");
                                    ui.selectable_value(&mut mode, BlendMode::Premultiplied, "Premultiplied");
                                });
                            if mode != mat.blend_mode {
                                mat.blend_mode = mode;
                                if mode != BlendMode::Alpha {
                                    mat.is_transparent = true;
                                }
                            }
                        });

                        // --- Textures: the base colour and the maps beside it ---
                        // A change to any of them is all it takes: `material_sync` builds the bind
                        // group again from the new sources the next frame.
                        ui.label(egui::RichText::new("Textures").strong());
                        if let Some(path) = texture_slot(ui, &mut state.borrow_mut(), "Base Color", mat.texture_source.as_deref()) {
                            mat.texture_source = path;
                            mat.material_type = gizmo_renderer::components::MaterialType::Pbr;
                        }
                        let mut maps = mat.maps.clone();
                        if let Some(path) = texture_slot(ui, &mut state.borrow_mut(), "Normal", maps.normal.as_deref()) {
                            maps.normal = path;
                        }
                        if maps.normal.is_some() {
                            ui.horizontal_wrapped(|ui| {
                                maps_key.diamond(ui, "normal_scale");
                                ui.label("Normal strength:");
                                super::key::fit_slider(ui);
                                ui.add(egui::Slider::new(&mut maps.normal_scale, 0.0..=2.0));
                            });
                        }
                        if let Some(path) = texture_slot(ui, &mut state.borrow_mut(), "Metallic-Roughness", maps.metallic_roughness.as_deref()) {
                            maps.metallic_roughness = path;
                        }
                        if let Some(path) = texture_slot(ui, &mut state.borrow_mut(), "Emissive", maps.emissive.as_deref()) {
                            maps.emissive = path;
                        }
                        if maps.emissive.is_some() {
                            ui.horizontal_wrapped(|ui| {
                                maps_key.diamond(ui, "emissive_factor");
                                ui.label("Emissive factor:");
                                let mut factor = maps.emissive_factor.to_array();
                                if ui.color_edit_button_rgb(&mut factor).changed() {
                                    maps.emissive_factor = gizmo_math::Vec3::from_array(factor);
                                }
                            });
                        }
                        if let Some(path) = texture_slot(ui, &mut state.borrow_mut(), "Occlusion", maps.occlusion.as_deref()) {
                            maps.occlusion = path;
                        }
                        if maps.occlusion.is_some() {
                            ui.horizontal_wrapped(|ui| {
                                maps_key.diamond(ui, "occlusion_strength");
                                ui.label("Occlusion strength:");
                                super::key::fit_slider(ui);
                                ui.add(egui::Slider::new(&mut maps.occlusion_strength, 0.0..=1.0));
                            });
                        }
                        if let Some(path) = texture_slot(ui, &mut state.borrow_mut(), "Height", maps.height.as_deref()) {
                            maps.height = path;
                        }
                        if maps.height.is_some() {
                            ui.horizontal_wrapped(|ui| {
                                maps_key.diamond(ui, "height_depth");
                                ui.label("Height depth:");
                                super::key::fit_slider(ui);
                                ui.add(egui::Slider::new(&mut maps.height_depth, 0.0..=0.5).suffix(" m"));
                            });
                        }
                        // Baked light, read at the mesh's second UV set (`MaterialMaps::lightmap`).
                        if let Some(path) = texture_slot(ui, &mut state.borrow_mut(), "Lightmap", maps.lightmap.as_deref()) {
                            maps.lightmap = path;
                        }
                        if maps.lightmap.is_some() {
                            ui.horizontal_wrapped(|ui| {
                                maps_key.diamond(ui, "lightmap_intensity");
                                ui.label("Lightmap intensity:");
                                super::key::fit_slider(ui);
                                ui.add(egui::Slider::new(&mut maps.lightmap_intensity, 0.0..=8.0));
                            });
                        }
                        // Every texture of the material is read through it: scale, then rotation,
                        // then offset. A scrolling surface keys the offset.
                        ui.label(egui::RichText::new("UV").strong());
                        ui.horizontal_wrapped(|ui| {
                            maps_key.diamond(ui, "uv_scale");
                            ui.label("Scale:");
                            ui.add(egui::DragValue::new(&mut maps.uv_scale[0]).speed(0.01).prefix("u "));
                            ui.add(egui::DragValue::new(&mut maps.uv_scale[1]).speed(0.01).prefix("v "));
                        });
                        ui.horizontal_wrapped(|ui| {
                            maps_key.diamond(ui, "uv_rotation");
                            ui.label("Rotation:");
                            let mut degrees = maps.uv_rotation.to_degrees();
                            if ui.add(egui::DragValue::new(&mut degrees).speed(1.0).suffix("°")).changed() {
                                maps.uv_rotation = degrees.to_radians();
                            }
                        });
                        ui.horizontal_wrapped(|ui| {
                            maps_key.diamond(ui, "uv_offset");
                            ui.label("Offset:");
                            ui.add(egui::DragValue::new(&mut maps.uv_offset[0]).speed(0.01).prefix("u "));
                            ui.add(egui::DragValue::new(&mut maps.uv_offset[1]).speed(0.01).prefix("v "));
                        });
                        if maps != mat.maps {
                            mat.maps = maps;
                        }
                    });
                });
            ui.add_space(4.0);
        }
    }
}

/// One texture slot: its name and path, a drop target for an image dragged from the asset browser,
/// and a button that clears it. `Some(new)` when the slot changed this frame.
fn texture_slot(
    ui: &mut egui::Ui,
    state: &mut EditorState,
    label: &str,
    current: Option<&str>,
) -> Option<Option<String>> {
    asset_slot(ui, state, label, current, &[".png", ".jpg", ".jpeg"])
}

/// One asset slot: its name and path, a drop target for a file of one of `extensions` dragged from
/// the asset browser, and a button that clears it. `Some(new)` when the slot changed this frame.
pub(crate) fn asset_slot(
    ui: &mut egui::Ui,
    state: &mut EditorState,
    label: &str,
    current: Option<&str>,
    extensions: &[&str],
) -> Option<Option<String>> {
    let mut result = None;
    ui.horizontal(|ui| {
        let width = (ui.available_width() - 28.0).max(60.0);
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(width, 24.0), egui::Sense::hover());
        let mut stroke = egui::Color32::from_rgb(50, 50, 50);
        if let Some(dragged) = state.dragged_asset.clone() {
            let accepted = extensions
                .iter()
                .any(|ext| dragged.to_lowercase().ends_with(ext));
            if accepted && response.hovered() {
                stroke = egui::Color32::YELLOW;
                if ui.input(|i| i.pointer.any_released()) {
                    state.log_info(&format!("{label} dokusu atandı: {dragged}"));
                    state.dragged_asset = None;
                    result = Some(Some(dragged));
                }
            }
        }
        ui.painter().rect_stroke(
            rect,
            2,
            egui::Stroke::new(1.0_f32, stroke),
            egui::StrokeKind::Inside,
        );
        let (text, color) = match current {
            Some(path) => (
                format!("{label}: {path}"),
                egui::Color32::from_rgb(100, 200, 255),
            ),
            None => (
                format!("{label}: (Doku Sürükle & Bırak)"),
                egui::Color32::GRAY,
            ),
        };
        ui.painter().with_clip_rect(rect).text(
            rect.left_center() + egui::vec2(8.0, 0.0),
            egui::Align2::LEFT_CENTER,
            text,
            egui::FontId::proportional(12.0),
            color,
        );
        if ui
            .add_enabled(current.is_some(), egui::Button::new("×").small())
            .on_hover_text("Clear")
            .clicked()
        {
            result = Some(None);
        }
    });
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use gizmo_core::world::World;
    use std::sync::Arc;

    /// A `Material` over an empty bind group, made on wgpu's noop backend: no GPU needed.
    fn material() -> Material {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::NOOP,
            backend_options: wgpu::BackendOptions {
                noop: wgpu::NoopBackendOptions {
                    enable: true,
                    ..Default::default()
                },
                ..Default::default()
            },
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter =
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
                .expect("the noop adapter");
        let (device, _queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
                .expect("a noop device");
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[],
        });
        Material::new(Arc::new(device.create_bind_group(
            &wgpu::BindGroupDescriptor {
                label: None,
                layout: &layout,
                entries: &[],
            },
        )))
    }

    fn texts(shapes: &[egui::epaint::ClippedShape]) -> Vec<String> {
        fn walk(shape: &egui::Shape, out: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(t) => out.push(t.galley.text().to_string()),
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                _ => {}
            }
        }
        let mut out = Vec::new();
        shapes.iter().for_each(|c| walk(&c.shape, &mut out));
        out
    }

    /// One frame of the material section, with the pointer at `pointer` (released there, if
    /// `release`), and the texts it painted.
    fn frame(
        ctx: &egui::Context,
        world: &World,
        entity: gizmo_core::entity::Entity,
        state: &mut EditorState,
        pointer: Option<egui::Pos2>,
        release: bool,
    ) -> (Vec<String>, Vec<(String, egui::Rect)>) {
        let mut input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(420.0, 2000.0),
            )),
            ..Default::default()
        };
        if let Some(p) = pointer {
            input.events.push(egui::Event::PointerMoved(p));
            if release {
                input.events.push(egui::Event::PointerButton {
                    pos: p,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: Default::default(),
                });
            }
        }
        let mut slots = Vec::new();
        let output = ctx.run_ui(input, |ui| {
            draw_material_section(ui, world, entity, state);
        });
        fn walk(shape: &egui::Shape, out: &mut Vec<(String, egui::Rect)>) {
            match shape {
                egui::Shape::Text(t) => {
                    out.push((t.galley.text().to_string(), shape.visual_bounding_rect()))
                }
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                _ => {}
            }
        }
        output
            .shapes
            .iter()
            .for_each(|c| walk(&c.shape, &mut slots));
        let t = texts(&output.shapes);
        output.drop_without_applying_deltas();
        (t, slots)
    }

    /// **A texture dropped on the Lightmap slot is the material's lightmap, and its intensity is
    /// offered then.** Every map slot is drawn, the lightmap's among them; before the drop there is
    /// no intensity slider, after it the material names the dropped file as its lightmap and the
    /// slider is there.
    #[test]
    fn a_texture_dropped_on_the_lightmap_slot_is_the_materials_lightmap() {
        let mut world = World::new();
        let entity = world.spawn();
        world.add_component(entity, material());
        let mut state = EditorState::default();
        let ctx = egui::Context::default();
        // A first frame to open the section (egui lays a collapsing header out over two frames).
        frame(&ctx, &world, entity, &mut state, None, false);
        let (before, slots) = frame(&ctx, &world, entity, &mut state, None, false);
        for slot in [
            "Normal",
            "Metallic-Roughness",
            "Emissive",
            "Occlusion",
            "Lightmap",
        ] {
            assert!(
                before.iter().any(|t| t.starts_with(&format!("{slot}:"))),
                "no {slot} slot in the material section: {before:?}"
            );
        }
        assert!(
            !before.iter().any(|t| t.contains("Lightmap intensity")),
            "an intensity for a lightmap the material has not got"
        );

        let at = slots
            .iter()
            .find(|(t, _)| t.starts_with("Lightmap:"))
            .map(|(_, r)| r.center())
            .expect("the lightmap slot");
        state.dragged_asset = Some("demo/assets/baked/room_lightmap.png".into());
        frame(&ctx, &world, entity, &mut state, Some(at), false);
        frame(&ctx, &world, entity, &mut state, Some(at), true);
        let maps = world.query::<&Material>().get(entity).unwrap().maps.clone();
        assert_eq!(
            maps.lightmap.as_deref(),
            Some("demo/assets/baked/room_lightmap.png"),
            "the drop did not set the lightmap"
        );
        let (after, _) = frame(&ctx, &world, entity, &mut state, None, false);
        assert!(
            after.iter().any(|t| t.contains("Lightmap intensity")),
            "no intensity for the lightmap the material has now: {after:?}"
        );
    }
}
