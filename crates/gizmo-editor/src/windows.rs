use crate::EditorState;

/// The build window: the target, the Build button, and the compiler output as it streams in.
pub fn ui_build_console(ui: &mut egui::Ui, state: &mut EditorState) {
    let is_building = state
        .build
        .is_building
        .load(std::sync::atomic::Ordering::Acquire);

    // Asenkron logları topla (Thread-safe)
    if let Some(rx) = &state.build.logs_rx {
        // Poison-recovery: mutex zehirlenmişse panik yerine iç değeri kurtar.
        while let Ok(log) = rx.lock().unwrap_or_else(|e| e.into_inner()).try_recv() {
            let lower_log = log.to_lowercase();
            let color = if lower_log.starts_with("error")
                || lower_log.contains("error[")
                || lower_log.contains("❌")
                || lower_log.contains("hata")
            {
                egui::Color32::RED
            } else if lower_log.contains("başarılı")
                || lower_log.contains("tamamlandı")
                || lower_log.contains("🎉")
            {
                egui::Color32::GREEN
            } else if lower_log.starts_with("warning") || lower_log.contains("⚠") {
                egui::Color32::YELLOW
            } else {
                egui::Color32::LIGHT_GRAY
            };
            state.build.cached_logs.push((log, color));
        }
    }

    let row_height = ui.text_style_height(&egui::TextStyle::Monospace);
    egui::ScrollArea::vertical().max_height(360.0).show_rows(
        ui,
        row_height,
        state.build.cached_logs.len(),
        |ui, row_range| {
            for (log, color) in &state.build.cached_logs[row_range] {
                ui.label(
                    egui::RichText::new(log)
                        .family(egui::FontFamily::Monospace)
                        .color(*color),
                );
            }
            if is_building {
                ui.scroll_to_cursor(Some(egui::Align::BOTTOM));
            }
        },
    );

    ui.separator();
    if !is_building && !state.build.cached_logs.is_empty() {
        if ui
            .button(egui::RichText::new("✖ Konsolu Temizle").strong())
            .clicked()
        {
            state.build.cached_logs.clear();
        }
    } else if is_building {
        ui.horizontal(|ui| {
            ui.add(egui::Spinner::new());
            ui.label(
                egui::RichText::new("Derleniyor, lütfen bekleyin...")
                    .strong()
                    .color(egui::Color32::YELLOW),
            );
        });
    }
}

/// The settings window — editor preferences and the post-process sliders.
pub fn ui_settings_window(ui: &mut egui::Ui, state: &mut EditorState) {
    egui::ScrollArea::vertical().show(ui, |ui| {
        // --- Kamera ---
        egui::CollapsingHeader::new("🎥 Kamera")
            .default_open(true)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Hareket Hızı:");
                    if ui
                        .add(
                            egui::Slider::new(&mut state.prefs.camera_speed, 1.0..=100.0)
                                .suffix(" m/s"),
                        )
                        .drag_stopped()
                    {
                        state.prefs.mark_dirty();
                    }
                });
            });

        ui.separator();

        // --- Snap ---
        egui::CollapsingHeader::new("🔧 Snap (Izgara Kilitleme)")
            .default_open(true)
            .show(ui, |ui| {
                ui.label(
                    egui::RichText::new("Ctrl basılıyken aktif olur.")
                        .weak()
                        .small(),
                );
                ui.horizontal(|ui| {
                    ui.label("Taşıma:");
                    if ui
                        .add(
                            egui::DragValue::new(&mut state.prefs.snap_translate)
                                .speed(0.05)
                                .range(0.01..=10.0)
                                .suffix(" m"),
                        )
                        .drag_stopped()
                    {
                        state.prefs.mark_dirty();
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Döndürme:");
                    if ui
                        .add(
                            egui::DragValue::new(&mut state.prefs.snap_rotate_deg)
                                .speed(1.0)
                                .range(1.0..=90.0)
                                .suffix("°"),
                        )
                        .drag_stopped()
                    {
                        state.prefs.mark_dirty();
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Ölçekleme:");
                    if ui
                        .add(
                            egui::DragValue::new(&mut state.prefs.snap_scale)
                                .speed(0.01)
                                .range(0.01..=5.0)
                                .suffix(" x"),
                        )
                        .drag_stopped()
                    {
                        state.prefs.mark_dirty();
                    }
                });
            });

        ui.separator();

        // --- Grid ---
        egui::CollapsingHeader::new("📐 Grid & Görünüm")
            .default_open(true)
            .show(ui, |ui| {
                if ui
                    .checkbox(&mut state.prefs.show_grid, "Grid Çizgilerini Göster")
                    .changed()
                {
                    state.prefs.mark_dirty();
                }
                ui.horizontal(|ui| {
                    ui.label("Gizmo Boyutu:");
                    if ui
                        .add(egui::Slider::new(&mut state.prefs.gizmo_size, 20.0..=200.0))
                        .drag_stopped()
                    {
                        state.prefs.mark_dirty();
                    }
                });
            });

        ui.separator();

        // --- Rendering ---
        egui::CollapsingHeader::new("🎨 Rendering & Post-Processing")
            .default_open(true)
            .show(ui, |ui| {
                ui.checkbox(&mut state.post_process.fxaa_enabled, "FXAA Anti-Aliasing");
                ui.label(
                    egui::RichText::new(
                        "Kenar yumuşatma — düşük GPU maliyeti ile pürüzsüz kenarlar.",
                    )
                    .weak()
                    .small(),
                );

                ui.separator();
                ui.heading("SSAO (Ekran Uzayı Ortam Gölgeleme)");
                // Disabled, with its reason. Until 2026-11-22 it did nothing: the panels drew through
                // the studio's own forward renderer, which had no G-buffer for SSAO to read. They
                // draw through the game path now, which draws SSAO as the game has it. A switch of
                // the editor's own would make the viewport differ from the game, which is what the
                // move was for; the setting is the renderer's (`Renderer::ssao`), where the game
                // sets it.
                //
                // Kapalı: paneller artık oyunun hattından çiziliyor ve SSAO'yu oyunun ayarıyla
                // gösteriyor. Editöre ait ayrı bir anahtar görünümü oyundan ayırırdı.
                ui.add_enabled_ui(false, |ui| {
                    ui.checkbox(&mut state.post_process.ssao_enabled, "SSAO Aktif")
                        .on_disabled_hover_text(
                            "Scene ve Game panelleri oyunun hattından çiziliyor; SSAO, oyunun \
                             kendi ayarıyla (Renderer::ssao) görünüyor. Editöre ait ayrı bir \
                             anahtar görünümü oyundan ayırırdı.\n\n\
                             Both panels draw through the game path, with SSAO as the game sets \
                             it (Renderer::ssao). An editor switch of its own would make the \
                             viewport differ from the game.",
                        );
                });

                ui.separator();
                // Bloom, tonemapping and depth of field used to be here as a second set of
                // sliders over the same editor-only struct — two panels writing values that
                // reached the editor viewport and nothing else. The look belongs to the scene, so
                // it is a component on the camera now, and one panel edits it. Pointing at that
                // panel is the honest thing for this section to do; drawing the sliders twice over
                // a copy nobody reads is what the whole defect was.
                ui.heading("Look / Post-Processing");
                ui.label(
                    egui::RichText::new(
                        "Bloom, vignette, aberrasyon, alan derinliği ve pozlama artık aktif \
                         kameranın üzerinde yaşıyor (PostProcess bileşeni + Camera::exposure), \
                         böylece sahneyle kaydedilir ve ihraç edilen oyuna geçer.\n\
                         Düzenlemek için: Inspector'da hiçbir şey seçili değilken açılan \
                         \"🌍 World & Environment Settings\" paneli.",
                    )
                    .weak()
                    .small(),
                );
            });

        ui.separator();

        // --- Düzeni Yönet ---
        egui::CollapsingHeader::new("🪟 Panel Düzeni")
            .default_open(false)
            .show(ui, |ui| {
                if ui.button("💾 Mevcut Düzeni Kaydet").clicked() {
                    if let Err(e) = state.save_layout() {
                        state.log_error(&format!("Layout kaydedilemedi: {}", e));
                    }
                }
                if ui.button("♻ Varsayılan Düzene Dön").clicked() {
                    state.reset_layout();
                }
            });

        ui.separator();

        // --- Hakkında ---
        egui::CollapsingHeader::new("ℹ️ Hakkında")
            .default_open(false)
            .show(ui, |ui| {
                ui.label("Gizmo Engine — Editör");
                ui.label(egui::RichText::new("Rust + WGPU + Egui").weak().small());
                ui.hyperlink_to(
                    "GitHub - Gizmo Engine",
                    "https://github.com/Gizmo-engine/Gizmo",
                );
            });
    });
}

/// The script editor window: the open file's text, and saving it back.
pub fn ui_script_editor(ui: &mut egui::Ui, state: &mut EditorState) {
    let has_script = state.script.active_path.is_some();
    let current_path = state.script.active_path.clone();

    ui.horizontal(|ui| {
        if let Some(path) = current_path {
            ui.label(format!("Düzenleniyor: {}", path));
            if ui.button("💾 Kaydet").clicked() {
                if let Err(e) =
                    std::fs::write(&path, state.script.active_content.as_deref().unwrap_or(""))
                {
                    state.log_error(&format!("Script kaydedilemedi: {}", e));
                } else {
                    state.log_info(&format!("Script kaydedildi: {}", path));
                    state.script.is_dirty = false;
                }
            }
        } else {
            ui.label("Yeni Script");
        }

        if state.script.pending_clear_confirm {
            let confirm_bg = egui::Color32::from_rgb(200, 50, 50);
            if ui
                .add(
                    egui::Button::new(
                        egui::RichText::new("⚠️ Onayla: Sil").color(egui::Color32::WHITE),
                    )
                    .fill(confirm_bg),
                )
                .clicked()
            {
                state.script.active_content = None;
                state.script.active_path = None;
                state.script.is_dirty = false;
                state.script.pending_clear_confirm = false;
            }
        } else {
            let clear_text = if state.script.is_dirty {
                "❌ İptal/Sil"
            } else {
                "❌ Temizle"
            };
            let clear_bg = if state.script.is_dirty {
                egui::Color32::from_rgb(150, 50, 50)
            } else {
                ui.visuals().widgets.inactive.bg_fill
            };
            if ui
                .add(
                    egui::Button::new(egui::RichText::new(clear_text).color(egui::Color32::WHITE))
                        .fill(clear_bg),
                )
                .clicked()
            {
                if state.script.is_dirty {
                    state.script.pending_clear_confirm = true;
                } else {
                    state.script.active_content = None;
                    state.script.active_path = None;
                    state.script.is_dirty = false;
                }
            }
        }
    });

    ui.separator();

    // Code Editor Alanı
    if has_script {
        // İçerik henüz string değilse boş olarak init edelim
        let content = state.script.active_content.get_or_insert_with(String::new);
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let response = ui.add_sized(
                    ui.available_size(),
                    // TODO: Syntax Highlight engine needed (egui_extras / custom)
                    egui::TextEdit::multiline(content)
                        .font(egui::TextStyle::Monospace) // Monospace font
                        .code_editor()
                        .lock_focus(true) // Tab tuşunun focus u kaçırmasını engelle
                        .desired_width(f32::INFINITY),
                );
                if response.changed() {
                    state.script.is_dirty = true;
                }
            });
    } else {
        ui.centered_and_justified(|ui| {
            ui.label("Görüntülemek veya düzenlemek için bir script seçin.");
        });
    }
}
