use crate::editor_state::EditorState;
use egui;
use gizmo_ai::components::NavAgent;
use gizmo_core::{EntityName, World};
use gizmo_physics_core::components::FluidSimulation;
use gizmo_renderer::components::ParticleEmitter;

/// The inspector's animation-player rows: the clips on the entity and which one is playing.
pub fn draw_animation_player_section(
    ui: &mut egui::Ui,
    world: &World,
    entity_id: gizmo_core::entity::Entity,
    _state: &mut EditorState,
) {
    // SAFETY: editor UI runs single-threaded in the egui draw; no concurrent World access.
    let mut anim_players =
        unsafe { world.query_unchecked::<&mut gizmo_renderer::components::AnimationPlayer>() };
    if let Some(mut player) = anim_players.get_mut(entity_id) {
        egui::CollapsingHeader::new(crate::theme::section_title("Animation Player"))
            .default_open(true)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Speed:");
                    ui.add(egui::DragValue::new(&mut player.speed).speed(0.1));
                });
                ui.checkbox(&mut player.loop_anim, "Loop Animation");

                let num_anims = player.animations.len();
                if num_anims > 0 {
                    ui.label(format!("Animations ({}):", num_anims));

                    let current_anim = player.active_animation;
                    let mut selected_anim = current_anim;

                    let mut anim_name = format!("Anim {}", current_anim);
                    if let Some(clip) = player.animations.get(current_anim) {
                        anim_name = clip.name.clone();
                    }

                    egui::ComboBox::from_id_salt(format!("anim_select_{}", entity_id.id()))
                        .selected_text(anim_name)
                        .show_ui(ui, |ui| {
                            for i in 0..num_anims {
                                let name = if let Some(clip) = player.animations.get(i) {
                                    clip.name.clone()
                                } else {
                                    format!("Anim {}", i)
                                };
                                ui.selectable_value(&mut selected_anim, i, name);
                            }
                        });

                    if selected_anim != current_anim {
                        // Yavaş geçiş (Cross-fade blending) başlat
                        player.prev_animation = Some(player.active_animation);
                        player.prev_time = player.current_time;
                        player.active_animation = selected_anim;
                        player.current_time = 0.0;
                        player.blend_time = 0.0;
                        player.blend_duration = 0.25; // Çeyrek saniyede blend
                    }

                    // Timeline progress slider
                    if let Some(clip) = player.animations.get(player.active_animation) {
                        let duration = clip.duration;
                        ui.horizontal(|ui| {
                            let is_playing = player.speed != 0.0;
                            let play_icon = if is_playing { "⏸" } else { "▶" };

                            if ui.button(play_icon).clicked() {
                                if is_playing {
                                    player.speed = 0.0;
                                } else {
                                    player.speed = 1.0;
                                }
                            }
                            if ui.button("⏹").clicked() {
                                player.speed = 0.0;
                                player.current_time = 0.0;
                            }

                            ui.add(
                                egui::Slider::new(&mut player.current_time, 0.0..=duration)
                                    .show_value(true)
                                    .text("s"),
                            );
                        });
                    }
                } else {
                    ui.label(
                        egui::RichText::new("⚠️ Modelde animasyon bulunamadı")
                            .color(egui::Color32::YELLOW),
                    );
                }
            });
    }

    let skeletons = world.query::<&gizmo_renderer::components::Skeleton>();
    if let Some(skel) = skeletons.get(entity_id) {
        egui::CollapsingHeader::new(crate::theme::section_title("Skeleton"))
            .default_open(true)
            .show(ui, |ui| {
                ui.label(format!("Joints: {}", skel.hierarchy.joints.len()));
            });
    }
}

/// The name row at the top of the inspector, and the rename it commits.
pub fn draw_name_section(
    ui: &mut egui::Ui,
    world: &World,
    entity_id: gizmo_core::entity::Entity,
    _state: &mut EditorState,
) {
    // SAFETY: editor UI runs single-threaded in the egui draw; no concurrent World access.
    let mut names = unsafe { world.query_unchecked::<&mut EntityName>() };
    {
        if let Some(mut name) = names.get_mut(entity_id) {
            ui.horizontal(|ui| {
                ui.label("İsim:");
                ui.text_edit_singleline(&mut name.0);
            });
            ui.separator();
        }
    }
}

/// The particle-emitter rows: rate, lifetime, velocity and the emitter's shape.
pub fn draw_particle_emitter_section(
    ui: &mut egui::Ui,
    world: &World,
    entity_id: gizmo_core::entity::Entity,
    _state: &mut EditorState,
) {
    // SAFETY: editor UI runs single-threaded in the egui draw; no concurrent World access.
    let mut emitters = unsafe { world.query_unchecked::<&mut ParticleEmitter>() };
    {
        if let Some(mut emitter) = emitters.get_mut(entity_id) {
            egui::CollapsingHeader::new(crate::theme::section_title("Particle Emitter"))
                .default_open(true)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label("Üretim Hızı (Rate):");
                        ui.add(egui::Slider::new(&mut emitter.spawn_rate, 0.0..=5000.0));
                    });
                    ui.horizontal(|ui| {
                        ui.label("Ömür (Lifespan):");
                        ui.add(egui::Slider::new(&mut emitter.lifespan, 0.1..=10.0));
                    });
                    ui.horizontal(|ui| {
                        ui.label("Başlangıç Boyutu:");
                        ui.add(egui::Slider::new(&mut emitter.size_start, 0.1..=10.0));
                    });
                    ui.horizontal(|ui| {
                        ui.label("Saçılma (Rnd):");
                        ui.add(egui::Slider::new(
                            &mut emitter.velocity_randomness,
                            0.0..=20.0,
                        ));
                    });
                    ui.horizontal(|ui| {
                        ui.label("Yerçekimi (Gravity ×):");
                        ui.add(egui::Slider::new(&mut emitter.gravity_scale, -1.0..=2.0));
                    });
                });
            ui.separator();
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
/// The script rows: which file is attached, and the properties it declares.
pub fn draw_script_section(
    ui: &mut egui::Ui,
    world: &World,
    entity_id: gizmo_core::entity::Entity,
    state: &mut EditorState,
) {
    let mut pending_text = None;
    let mut file_path = String::new();
    // SAFETY: editor UI runs single-threaded in the egui draw; no concurrent World access.
    let mut scripts = unsafe { world.query_unchecked::<&mut gizmo_scripting::Script>() };
    {
        if let Some(mut script) = scripts.get_mut(entity_id) {
            file_path = script.file_path.clone();
            egui::CollapsingHeader::new(crate::theme::section_title("Script"))
                .default_open(true)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label("Dosya Yolu:");
                        ui.text_edit_singleline(&mut script.file_path);
                    });

                    if ui.button("Düzenle").clicked() {
                        let text = std::fs::read_to_string(&script.file_path)
                            .unwrap_or_else(|_| "".to_string());
                        pending_text = Some(text);
                        state.log_info("Düzenle butonuna basıldı! Dosya okunmaya çalışılıyor...");
                    }

                    crate::inspector::script::draw_script_properties(ui, world, &mut script, state);
                });
            ui.separator();
        }
    }

    if let Some(content) = pending_text {
        state.script.active_content = Some(content);
        state.script.active_path = Some(file_path);
        state.script.is_dirty = false;
        state.script.pending_clear_confirm = false;
        state.script.open = true; // Request opening the tab safely
    }
}

/// The script rows on wasm, where there is no filesystem to browse: a stub that draws nothing.
///
/// It needs its own doc comment because `missing_docs` is per-target in exactly the way the wasm
/// clippy job exists to catch — the native lint never compiles this arm, so the crate read as
/// fully documented while this one function was not. See the `wasm` job in `.github/workflows/ci.yml`.
#[cfg(target_arch = "wasm32")]
pub fn draw_script_section(
    _ui: &mut egui::Ui,
    _world: &World,
    _entity_id: gizmo_core::entity::Entity,
    _state: &mut EditorState,
) {
}

/// The terrain rows, including the generate request the studio acts on.
pub fn draw_terrain_section(
    ui: &mut egui::Ui,
    world: &World,
    entity_id: gizmo_core::entity::Entity,
    state: &mut EditorState,
) {
    // SAFETY: editor UI runs single-threaded in the egui draw; no concurrent World access.
    let mut terrains =
        unsafe { world.query_unchecked::<&mut gizmo_renderer::components::Terrain>() };
    {
        if let Some(mut terrain) = terrains.get_mut(entity_id) {
            let mut changed = false;
            egui::CollapsingHeader::new(crate::theme::section_title("Terrain"))
                .default_open(true)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label("Dosya Yolu:");
                        ui.text_edit_singleline(&mut terrain.heightmap_path);
                    });
                    ui.label(format!("Boyut: {}x{}", terrain.width, terrain.depth));
                    ui.horizontal(|ui| {
                        ui.label("Genişlik (X):");
                        if ui
                            .add(egui::Slider::new(&mut terrain.width, 10.0..=1000.0).suffix("m"))
                            .changed()
                        {
                            changed = true;
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("Derinlik (Z):");
                        if ui
                            .add(egui::Slider::new(&mut terrain.depth, 10.0..=1000.0).suffix("m"))
                            .changed()
                        {
                            changed = true;
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("Maks. Yükseklik:");
                        if ui
                            .add(
                                egui::Slider::new(&mut terrain.max_height, 1.0..=500.0).suffix("m"),
                            )
                            .changed()
                        {
                            changed = true;
                        }
                    });
                });
            if changed {
                state.generate_terrain_requests.push(entity_id);
            }
            ui.separator();
        }
    }
}

/// The fluid rows: the scene's fluid, every dial the solver reads.
pub fn draw_fluid_section(
    ui: &mut egui::Ui,
    world: &World,
    entity_id: gizmo_core::entity::Entity,
    state: &mut EditorState,
) {
    // SAFETY: editor UI runs single-threaded in the egui draw; no concurrent World access.
    let mut fluids = unsafe { world.query_unchecked::<&mut FluidSimulation>() };
    let Some(mut fluid) = fluids.get_mut(entity_id) else {
        return;
    };
    let fluid = &mut *fluid;
    egui::CollapsingHeader::new(crate::theme::section_title("Fluid (GPU)"))
        .default_open(true)
        .show(ui, |ui| {
            let row = |ui: &mut egui::Ui,
                       label: &str,
                       value: &mut f32,
                       speed: f64,
                       range: std::ops::RangeInclusive<f32>| {
                ui.horizontal(|ui| {
                    ui.label(label);
                    ui.add(egui::DragValue::new(value).speed(speed).range(range));
                });
            };
            row(
                ui,
                "Rest density (kg/m³):",
                &mut fluid.target_density,
                1.0,
                100.0..=3000.0,
            );
            row(
                ui,
                "Relaxation ε (lower = stiffer):",
                &mut fluid.relaxation,
                10.0,
                1.0..=10_000.0,
            );
            row(ui, "Viscosity:", &mut fluid.viscosity, 0.001, 0.0..=1.0);
            row(ui, "XSPH:", &mut fluid.xsph, 0.005, 0.0..=1.0);
            row(ui, "Vorticity:", &mut fluid.vorticity, 0.01, 0.0..=5.0);
            row(
                ui,
                "Surface tension:",
                &mut fluid.surface_tension,
                0.01,
                0.0..=5.0,
            );
            row(ui, "Cohesion:", &mut fluid.cohesion, 0.001, 0.0..=1.0);
            row(ui, "Gravity (m/s²):", &mut fluid.gravity, 0.1, -50.0..=50.0);
            row(
                ui,
                "Particle radius (m):",
                &mut fluid.particle_radius,
                0.005,
                0.02..=1.0,
            );
            ui.horizontal(|ui| {
                ui.label("Solver iterations:");
                ui.add(egui::DragValue::new(&mut fluid.solver_iterations).range(1..=32));
            });
            ui.horizontal(|ui| {
                ui.label("Particles:");
                ui.add(
                    egui::DragValue::new(&mut fluid.particles)
                        .speed(100.0)
                        .range(0..=1_000_000),
                );
            });
            for (label, v) in [
                ("Box min:", &mut fluid.bounds_min),
                ("Box max:", &mut fluid.bounds_max),
            ] {
                ui.horizontal(|ui| {
                    ui.label(label);
                    ui.add(egui::DragValue::new(&mut v.x).speed(0.1).prefix("X: "));
                    ui.add(egui::DragValue::new(&mut v.y).speed(0.1).prefix("Y: "));
                    ui.add(egui::DragValue::new(&mut v.z).speed(0.1).prefix("Z: "));
                });
            }
            ui.label("A new box, particle size or count lays the water out again.");
            if ui.button("🗑 Bileşeni Sil").clicked() {
                state.remove_component_request = Some((entity_id, "FluidSimulation".to_string()));
            }
        });
    ui.separator();
}

/// The AI rows: the navigation agent and its current target.
pub fn draw_ai_section(
    ui: &mut egui::Ui,
    world: &World,
    entity_id: gizmo_core::entity::Entity,
    _state: &mut EditorState,
) {
    // SAFETY: editor UI runs single-threaded in the egui draw; no concurrent World access.
    let mut agents = unsafe { world.query_unchecked::<&mut NavAgent>() };
    let mut remove = false;
    {
        if let Some(mut agent) = agents.get_mut(entity_id) {
            egui::CollapsingHeader::new(crate::theme::section_title("AI NavAgent"))
                .default_open(true)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label("Maks Hız:");
                        ui.add(
                            egui::DragValue::new(&mut agent.max_speed)
                                .speed(0.1)
                                .range(0.1..=100.0),
                        );
                    });

                    ui.horizontal(|ui| {
                        ui.label("Steering (Dönüş) Gücü:");
                        ui.add(
                            egui::DragValue::new(&mut agent.steering_force)
                                .speed(0.1)
                                .range(0.1..=100.0),
                        );
                    });

                    ui.horizontal(|ui| {
                        ui.label("Varış Yarıçapı:");
                        ui.add(
                            egui::DragValue::new(&mut agent.arrival_radius)
                                .speed(0.1)
                                .range(0.1..=10.0),
                        );
                    });

                    ui.horizontal(|ui| {
                        ui.label("Ayrışma Yarıçapı:");
                        ui.add(
                            egui::DragValue::new(&mut agent.separation_radius)
                                .speed(0.05)
                                .range(0.0..=10.0),
                        );
                    });

                    ui.horizontal(|ui| {
                        ui.label("Ayrışma Ağırlığı:");
                        ui.add(
                            egui::DragValue::new(&mut agent.separation_weight)
                                .speed(0.05)
                                .range(0.0..=10.0),
                        );
                    });

                    let state_str = match agent.state {
                        gizmo_ai::components::NavAgentState::Idle => "Bekliyor",
                        gizmo_ai::components::NavAgentState::Moving => "Hareket Ediyor",
                        gizmo_ai::components::NavAgentState::Reached => "Ulaştı",
                        gizmo_ai::components::NavAgentState::Stuck => "Sıkıştı",
                        _ => "Bilinmiyor",
                    };
                    ui.label(format!("Durum: {}", state_str));

                    if let Some(target) = agent.target {
                        ui.label(format!(
                            "Hedef: {:.1}, {:.1}, {:.1}",
                            target.x, target.y, target.z
                        ));
                    } else {
                        ui.label("Hedef: Yok");
                    }

                    ui.label(format!("Rota Uzunluğu: {}", agent.path_len()));

                    // Every other section that can be added can be removed; this one could be
                    // neither until the component reached the ➕ menu and the scene format.
                    ui.separator();
                    if ui.button("🗑 Bileşeni Sil").clicked() {
                        remove = true;
                    }
                });
            ui.separator();
        }
    }

    // The request is recorded, not performed: a panel cannot mutate the world while egui is
    // drawing it, so `scene_ops` drains this next frame — the editor's whole action protocol.
    if remove {
        _state.remove_component_request = Some((entity_id, "NavAgent".to_string()));
    }
}

// === YARDIMCI FONKSİYONLAR ===

/// One section per component the world's `ComponentRegistry` can turn into JSON and back that
/// no dedicated section above already draws — which is how a **game's own** components appear.
///
/// Register them with `ComponentRegistry::register_editable` (or `gizmo::register_editor_component`)
/// and they are shown, edited field by field, removable from here and addable from ➕. A type
/// registered with plain `register_serializable` is shown and edited but has no remove button:
/// the registry does not know how to take it off.
///
/// (Named for what it was once meant to be: it is not about reflection probes, and never was.)
pub fn draw_reflection_section(
    ui: &mut egui::Ui,
    world: &World,
    entity_id: gizmo_core::entity::Entity,
    state: &mut EditorState,
) {
    let skip_names = [
        "EntityName",
        "Transform",
        "Velocity",
        "RigidBody",
        "Collider",
        "Camera",
        "PointLight",
        "Material",
        "ParticleEmitter",
        "Terrain",
        "Script",
        "FluidSimulation",
        "NavAgent",
        "BehaviorTree",
    ];

    if let Some(registry) = world.get_resource::<gizmo_core::ComponentRegistry>() {
        let types = world.entity_component_types(entity_id);

        // A component defined at runtime has no Rust type, so no registration to edit it through.
        for tid in types.into_iter().filter_map(|key| key.type_id()) {
            if let Some(reg) = registry.get_registration(tid) {
                if skip_names.contains(&reg.name.as_str()) {
                    continue;
                }

                if let (Some(get_json), Some(set_json)) = (reg.get_json_fn, reg.set_json_fn) {
                    if let Some(ptr) = world.get_component_ptr(entity_id, tid) {
                        if let Ok(mut val) = get_json(ptr) {
                            let mut changed = false;
                            let mut remove = false;
                            let removable = registry.remove_fn(&reg.name).is_some();
                            egui::CollapsingHeader::new(crate::theme::section_title(&reg.name))
                                .id_salt(("game_component", &reg.name))
                                .default_open(true)
                                .show(ui, |ui| {
                                    // The top-level object's own label would repeat the header,
                                    // so its fields are drawn directly.
                                    if let serde_json::Value::Object(map) = &mut val {
                                        for (k, v) in map.iter_mut() {
                                            // A field the game registered as animatable
                                            // (`"Health.hp"`) gets its ◆, as an engine field does.
                                            let property = format!("{}.{k}", reg.name);
                                            if super::key::keyable(world, entity_id, &property) {
                                                ui.horizontal(|ui| {
                                                    super::key::diamond(
                                                        ui, world, state, entity_id, &property,
                                                    );
                                                    ui.vertical(|ui| {
                                                        changed |= draw_json_value(ui, k, v)
                                                    });
                                                });
                                            } else {
                                                changed |= draw_json_value(ui, k, v);
                                            }
                                        }
                                    } else {
                                        changed |= draw_json_value(ui, "değer", &mut val);
                                    }
                                    if removable {
                                        ui.separator();
                                        if ui.button("🗑 Bileşeni Sil").clicked() {
                                            remove = true;
                                        }
                                    }
                                });
                            ui.separator();
                            if changed {
                                state.pending_json_updates.push((entity_id, set_json, val));
                            }
                            if remove {
                                state.remove_component_request =
                                    Some((entity_id, reg.name.clone()));
                            }
                        }
                    }
                }
            }
        }
    }
}

/// The fighting-game hitbox rows — the volume that deals damage.
pub fn draw_hitbox_section(
    ui: &mut egui::Ui,
    world: &World,
    entity_id: gizmo_core::entity::Entity,
    _state: &mut EditorState,
) {
    // SAFETY: editor UI runs single-threaded in the egui draw; no concurrent World access.
    let mut hitboxes =
        unsafe { world.query_unchecked::<&mut gizmo_physics_core::components::Hitbox>() };
    if let Some(mut hitbox) = hitboxes.get_mut(entity_id) {
        egui::CollapsingHeader::new(crate::theme::section_title("Hitbox"))
            .default_open(true)
            .show(ui, |ui| {
                ui.checkbox(&mut hitbox.active, "Aktif (Vurabilir)");
                ui.horizontal(|ui| {
                    ui.label("Damage:");
                    ui.add(egui::DragValue::new(&mut hitbox.damage).speed(1.0));
                });

                // Which move owns this box. Empty = every move, which is right for a fighter with
                // one hitbox and wrong the moment there are two — a jab's fist and a kick's foot
                // would otherwise both go live on either move.
                ui.horizontal(|ui| {
                    ui.label("Hareket (boş = hepsi):");
                    let mut name = hitbox.move_name.clone().unwrap_or_default();
                    if ui.text_edit_singleline(&mut name).changed() {
                        hitbox.move_name = if name.trim().is_empty() {
                            None
                        } else {
                            Some(name)
                        };
                    }
                });

                ui.label("Offset:");
                ui.horizontal(|ui| {
                    ui.add(
                        egui::DragValue::new(&mut hitbox.offset.x)
                            .speed(0.1)
                            .prefix("X: "),
                    );
                    ui.add(
                        egui::DragValue::new(&mut hitbox.offset.y)
                            .speed(0.1)
                            .prefix("Y: "),
                    );
                    ui.add(
                        egui::DragValue::new(&mut hitbox.offset.z)
                            .speed(0.1)
                            .prefix("Z: "),
                    );
                });

                ui.label("Half Extents (Boyut):");
                ui.horizontal(|ui| {
                    ui.add(
                        egui::DragValue::new(&mut hitbox.half_extents.x)
                            .speed(0.1)
                            .prefix("X: "),
                    );
                    ui.add(
                        egui::DragValue::new(&mut hitbox.half_extents.y)
                            .speed(0.1)
                            .prefix("Y: "),
                    );
                    ui.add(
                        egui::DragValue::new(&mut hitbox.half_extents.z)
                            .speed(0.1)
                            .prefix("Z: "),
                    );
                });

                if ui.button("🗑 Bileşeni Sil").clicked() {
                    _state.remove_component_request = Some((entity_id, "Hitbox".to_string()));
                }
            });
    }
}

/// The fighting-game hurtbox rows — the volume that takes it.
pub fn draw_hurtbox_section(
    ui: &mut egui::Ui,
    world: &World,
    entity_id: gizmo_core::entity::Entity,
    _state: &mut EditorState,
) {
    // SAFETY: editor UI runs single-threaded in the egui draw; no concurrent World access.
    let mut hurtboxes =
        unsafe { world.query_unchecked::<&mut gizmo_physics_core::components::Hurtbox>() };
    if let Some(mut hurtbox) = hurtboxes.get_mut(entity_id) {
        egui::CollapsingHeader::new(crate::theme::section_title("Hurtbox"))
            .default_open(true)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Damage Multiplier:");
                    ui.add(egui::DragValue::new(&mut hurtbox.damage_multiplier).speed(0.1));
                });

                ui.label("Offset:");
                ui.horizontal(|ui| {
                    ui.add(
                        egui::DragValue::new(&mut hurtbox.offset.x)
                            .speed(0.1)
                            .prefix("X: "),
                    );
                    ui.add(
                        egui::DragValue::new(&mut hurtbox.offset.y)
                            .speed(0.1)
                            .prefix("Y: "),
                    );
                    ui.add(
                        egui::DragValue::new(&mut hurtbox.offset.z)
                            .speed(0.1)
                            .prefix("Z: "),
                    );
                });

                ui.label("Half Extents (Boyut):");
                ui.horizontal(|ui| {
                    ui.add(
                        egui::DragValue::new(&mut hurtbox.half_extents.x)
                            .speed(0.1)
                            .prefix("X: "),
                    );
                    ui.add(
                        egui::DragValue::new(&mut hurtbox.half_extents.y)
                            .speed(0.1)
                            .prefix("Y: "),
                    );
                    ui.add(
                        egui::DragValue::new(&mut hurtbox.half_extents.z)
                            .speed(0.1)
                            .prefix("Z: "),
                    );
                });

                if ui.button("🗑 Bileşeni Sil").clicked() {
                    _state.remove_component_request = Some((entity_id, "Hurtbox".to_string()));
                }
            });
    }
}

/// The entity a bone attachment typed as id `id` points at: the live one on that id, generation and
/// all. It was `Entity::new(id, 0)`, which is a dead entity's handle once the id has been reused, and
/// the attachment then followed nothing. An id nobody holds keeps the number, so the field can be
/// scrolled through ids that are not in use.
/// The name of the model whose skeleton an attachment on `entity` follows — the nearest ancestor
/// carrying a `Skeleton` — or what to do when there is none.
fn attachment_skeleton_label(world: &World, entity: gizmo_core::entity::Entity) -> String {
    use gizmo_core::component::Parent;
    let parents = world.query::<&Parent>();
    let skeletons = world.query::<&gizmo_renderer::components::Skeleton>();
    let names = world.query::<&gizmo_core::component::EntityName>();
    let mut at = entity;
    for _ in 0..256 {
        let Some(parent) = parents.get(at).and_then(|p| world.live(p.0)) else {
            break;
        };
        at = parent;
        if skeletons.get(at).is_some() {
            return names
                .get(at)
                .map_or_else(|| format!("#{}", at.id()), |n| n.0.clone());
        }
    }
    "(yok — varlığı modelin altına bağla)".to_string()
}

/// The bone-attachment rows: which skeleton bone the entity rides.
pub fn draw_bone_attachment_section(
    ui: &mut egui::Ui,
    world: &World,
    entity_id: gizmo_core::entity::Entity,
    _state: &mut EditorState,
) {
    // SAFETY: editor UI runs single-threaded in the egui draw; no concurrent World access.
    let mut attachments =
        unsafe { world.query_unchecked::<&mut gizmo_renderer::components::BoneAttachment>() };
    if let Some(mut attachment) = attachments.get_mut(entity_id) {
        egui::CollapsingHeader::new(crate::theme::section_title("Bone Attachment"))
            .default_open(true)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    // Which skeleton: the nearest ancestor carrying one. Parent the entity under
                    // the model to attach it.
                    ui.label("İskelet:");
                    ui.label(attachment_skeleton_label(world, entity_id));
                });
                ui.horizontal(|ui| {
                    ui.label("Bone Index:");
                    ui.add(egui::DragValue::new(&mut attachment.bone_index));
                });

                if ui.button("🗑 Bileşeni Sil").clicked() {
                    _state.remove_component_request =
                        Some((entity_id, "BoneAttachment".to_string()));
                }
            });
    }
}

/// Draws an editable row for one `serde_json::Value`, recursing into objects and arrays.
///
/// This is how the inspector edits a component whose type it does not know: the component is
/// round-tripped through JSON, edited here, and written back by the function pointer stored
/// beside it in `pending_json_updates`. Returns whether anything changed.
pub fn draw_json_value(ui: &mut egui::Ui, name: &str, value: &mut serde_json::Value) -> bool {
    let mut changed = false;
    match value {
        // Integers FIRST, and kept integers. `as_f64` answers for every number, so checking it
        // first — as this did — showed a `u32` as a float drag and wrote `4.0` back, which
        // `serde_json` refuses to deserialize into an integer: dragging a game's `lives` field
        // did nothing but log an error. Unsigned stays non-negative, for the same reason.
        serde_json::Value::Number(num) if num.is_u64() => {
            let mut v = num.as_u64().unwrap_or(0);
            ui.horizontal(|ui| {
                ui.label(name);
                if ui.add(egui::DragValue::new(&mut v)).changed() {
                    *num = serde_json::Number::from(v);
                    changed = true;
                }
            });
        }
        serde_json::Value::Number(num) if num.is_i64() => {
            let mut v = num.as_i64().unwrap_or(0);
            ui.horizontal(|ui| {
                ui.label(name);
                if ui.add(egui::DragValue::new(&mut v)).changed() {
                    *num = serde_json::Number::from(v);
                    changed = true;
                }
            });
        }
        serde_json::Value::Number(num) => {
            let mut v = num.as_f64().unwrap_or(0.0);
            ui.horizontal(|ui| {
                ui.label(name);
                if ui.add(egui::DragValue::new(&mut v).speed(0.1)).changed() {
                    if let Some(n) = serde_json::Number::from_f64(v) {
                        *num = n;
                        changed = true;
                    }
                }
            });
        }
        // `Option::None`, and anything else serde writes as null: shown, not editable — there is
        // no value to edit and no type to make one from.
        serde_json::Value::Null => {
            ui.horizontal(|ui| {
                ui.label(name);
                ui.label(egui::RichText::new("— (yok)").weak());
            });
        }
        serde_json::Value::Bool(b) => {
            ui.horizontal(|ui| {
                if ui.checkbox(b, name).changed() {
                    changed = true;
                }
            });
        }
        serde_json::Value::String(s) => {
            ui.horizontal(|ui| {
                ui.label(name);
                if ui.text_edit_singleline(s).changed() {
                    changed = true;
                }
            });
        }
        serde_json::Value::Object(map) => {
            ui.vertical(|ui| {
                ui.label(name);
                ui.indent(name, |ui| {
                    for (k, v) in map.iter_mut() {
                        if draw_json_value(ui, k, v) {
                            changed = true;
                        }
                    }
                });
            });
        }
        serde_json::Value::Array(arr) => {
            ui.vertical(|ui| {
                ui.label(format!("{} (Dizi)", name));
                ui.indent(name, |ui| {
                    for (i, v) in arr.iter_mut().enumerate() {
                        if draw_json_value(ui, &format!("[{}]", i), v) {
                            changed = true;
                        }
                    }
                });
            });
        }
    }
    changed
}

/// The fighter-controller rows: health, stance, and — read-only, because the engine's fight clock
/// owns them — the move in flight and the frame counters that freeze it.
///
/// The live half was missing entirely: the section drew six authoring fields and not one of
/// `active_move`, `current_move_frame`, `hitstop_frames` or `hitstun_frames`, so
/// `fighter_frame_system` could count a whole move out and the inspector showed nothing moving.
/// It did not draw `max_health` either — the denominator of the health bar the studio's own fight
/// HUD paints from the field right above it.
pub fn draw_fighter_controller_section(
    ui: &mut egui::Ui,
    world: &World,
    entity_id: gizmo_core::entity::Entity,
    _state: &mut EditorState,
) {
    // SAFETY: editor UI runs single-threaded in the egui draw; no concurrent World access.
    let mut controllers = unsafe {
        world.query_unchecked::<&mut gizmo_physics_core::components::FighterController>()
    };
    if let Some(mut fighter) = controllers.get_mut(entity_id) {
        egui::CollapsingHeader::new(crate::theme::section_title("Fighter Controller"))
            .default_open(true)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Player ID:");
                    ui.add(egui::DragValue::new(&mut fighter.player_id).speed(1.0));
                });

                ui.horizontal(|ui| {
                    ui.label("Health:");
                    ui.add(egui::DragValue::new(&mut fighter.health).speed(1.0));
                    ui.label("/");
                    ui.add(egui::DragValue::new(&mut fighter.max_health).speed(1.0));
                });

                ui.checkbox(&mut fighter.is_blocking, "Blocking");
                ui.checkbox(&mut fighter.is_crouching, "Crouching");

                // ── The live half: what the fight clock is doing to this fighter right now ──
                //
                // Read-only on purpose. `fighter_frame_system` writes these every fixed step, so
                // a drag here would be overwritten before the next frame is drawn — a control
                // that fights the engine reads as a broken control.
                ui.separator();
                match &fighter.active_move {
                    Some(m) => {
                        let fd = &m.frame_data;
                        let total = fd.total_frames();
                        let frame = fighter.current_move_frame;
                        let phase = if frame < fd.startup {
                            "startup"
                        } else if frame < fd.startup + fd.active {
                            "AKTİF"
                        } else {
                            "recovery"
                        };
                        ui.label(format!(
                            "Hareket: {}  —  kare {}/{}  ({})",
                            if m.name.is_empty() {
                                "(isimsiz)"
                            } else {
                                &m.name
                            },
                            frame,
                            total,
                            phase
                        ));
                        ui.label(format!(
                            "  {} startup / {} aktif / {} recovery · {:.0} hasar",
                            fd.startup, fd.active, fd.recovery, fd.damage
                        ));
                    }
                    None => {
                        ui.label("Hareket: yok (nötr)");
                    }
                }
                ui.label(format!(
                    "Hitstop: {} · Hitstun: {}{}",
                    fighter.hitstop_frames,
                    fighter.hitstun_frames,
                    if fighter.is_locked() {
                        "  — KİLİTLİ"
                    } else {
                        ""
                    }
                ));
                ui.separator();

                ui.horizontal(|ui| {
                    ui.label("Walk Speed:");
                    ui.add(egui::DragValue::new(&mut fighter.walk_speed).speed(0.1));
                });
                ui.horizontal(|ui| {
                    ui.label("Dash Speed:");
                    ui.add(egui::DragValue::new(&mut fighter.dash_speed).speed(0.1));
                });

                if ui.button("🗑 Bileşeni Sil").clicked() {
                    _state.remove_component_request =
                        Some((entity_id, "FighterController".to_string()));
                }
            });
    }
}

/// The prototype's MESH RENDERER section — for now, the one control on it that the engine can
/// answer: whether this object casts a shadow, and whether it is drawn.
///
/// The prototype also shows the mesh and material asset names and an LOD bias. Those need asset
/// identities and a bias field that do not exist yet (`docs/ENGINE.md` §3), and a section
/// that displayed them as blanks would be worse than one that shows what it has.
pub fn draw_mesh_renderer_section(
    ui: &mut egui::Ui,
    world: &World,
    entity_id: gizmo_core::entity::Entity,
    _state: &mut EditorState,
) {
    use gizmo_renderer::components::{MeshRenderer, ShadowCasting};

    // SAFETY: the editor UI runs single-threaded inside the egui draw; no concurrent World access.
    let mut renderers = unsafe { world.query_unchecked::<&mut MeshRenderer>() };
    let Some(mut renderer) = renderers.get_mut(entity_id) else {
        return;
    };

    egui::CollapsingHeader::new(crate::theme::section_title("Mesh Renderer"))
        .default_open(true)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label("LOD bias:");
                ui.add(
                    egui::DragValue::new(&mut renderer.lod_bias)
                        .speed(0.05)
                        .range(0.1..=8.0),
                )
                .on_hover_text("1'in üstü daha uzakta bile yüksek detayı korur");
            });
            ui.horizontal(|ui| {
                ui.label("Cast shadow:");
                crate::theme::segmented(
                    ui,
                    &mut renderer.shadows,
                    &[
                        (ShadowCasting::On, "On"),
                        (ShadowCasting::Off, "Off"),
                        (ShadowCasting::Only, "Only"),
                    ],
                );
            });
            ui.checkbox(&mut renderer.receives_shadows, "Receive shadows")
                .on_hover_text("Kapalıyken bu nesneye gölge düşmez (güneş, yerel ışıklar, temas gölgesi).");
            ui.checkbox(&mut renderer.fog_of_war, "Fog of war")
                .on_hover_text("Kapalıyken savaş sisi bu nesneyi karartmaz (bir strateji oyununun suyu, binaları, birimleri).");
            ui.horizontal(|ui| {
                let mut on = renderer.clip_above.is_some();
                if ui.checkbox(&mut on, "Clip above:").on_hover_text("Bu dünya yüksekliğinin üstü çizilmez (gölgesi de); kesikten görünen iç yüzler yukarı bakan bir yüzey gibi aydınlanır.").changed() {
                    renderer.clip_above = on.then_some(1.0);
                }
                if let Some(h) = renderer.clip_above.as_mut() {
                    ui.add(egui::DragValue::new(h).speed(0.02));
                }
            });
            ui.horizontal(|ui| {
                ui.label("Render order:");
                ui.add(egui::DragValue::new(&mut renderer.render_order).speed(0.1))
                    .on_hover_text("Saydam çizimlerin sırası (three.js'in renderOrder'ı): küçük olan önce çizilir, aynı sıradakiler arkadan öne.");
            });
        });
    ui.separator();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An attachment with no skeleton above it says how to give it one: its skeleton is the
    /// hierarchy's answer, not an id typed in.
    #[test]
    fn an_attachment_without_a_skeleton_above_says_to_parent_it() {
        let mut world = World::new();
        let model = world.spawn();
        let sword = world.spawn();
        world.add_component(sword, gizmo_core::component::Parent(model));
        assert!(attachment_skeleton_label(&world, sword).contains("altına bağla"));
        assert!(
            attachment_skeleton_label(&world, model).contains("altına bağla"),
            "no parent at all"
        );
    }
    use gizmo_physics_core::components::fighter::{CombatMove, FighterController, FrameData};

    /// Every string the frame painted, flattened out of the nested `Shape::Vec`s.
    fn painted_text(output: &egui::FullOutput) -> Vec<String> {
        fn scan(shape: &egui::Shape, out: &mut Vec<String>) {
            match shape {
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| scan(s, out)),
                egui::Shape::Text(t) => out.push(t.galley.text().to_string()),
                _ => {}
            }
        }
        let mut out = Vec::new();
        output.shapes.iter().for_each(|s| scan(&s.shape, &mut out));
        out
    }

    /// **The inspector shows what the fight clock is doing.**
    ///
    /// It showed none of it: six authoring fields and not one of `active_move`,
    /// `current_move_frame`, `hitstop_frames` or `hitstun_frames`. So `fighter_frame_system` could
    /// count a jab from startup through recovery and the panel a user was staring at never moved —
    /// the clock was correct and unobservable, which for an editor is most of the way to absent.
    ///
    /// Driven headlessly (`Context::run_ui`), so it needs no window and no GPU and asserts the
    /// text the frame actually painted rather than that the code was called.
    #[test]
    fn the_fighter_section_paints_the_move_in_flight_and_its_counters() {
        let mut world = World::new();
        let entity = world.spawn();
        // `FrameData`/`CombatMove` are `#[non_exhaustive]`, so from outside their crate they are
        // built by `default()` and assigned into — the same shape the scripting crate's
        // `SetFighterMove` handler uses.
        let mut frame_data = FrameData::default();
        frame_data.startup = 5;
        frame_data.active = 3;
        frame_data.recovery = 2;
        let mut combat_move = CombatMove::default();
        combat_move.name = "Jab".to_string();
        combat_move.frame_data = frame_data;

        let mut fighter = FighterController::new(2);
        fighter.active_move = Some(combat_move);
        // Frame 6 of 10: inside the 5..8 active window, and frozen for two more frames.
        fighter.current_move_frame = 6;
        fighter.apply_hitstop(2);
        world.add_component(entity, fighter);

        let mut state = EditorState::default();
        let ctx = egui::Context::default();
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            draw_fighter_controller_section(ui, &world, entity, &mut state);
        });
        let painted = painted_text(&output).join("\n");
        output.drop_without_applying_deltas();

        assert!(
            painted.contains("Jab") && painted.contains("kare 6/10"),
            "the move in flight and how far through it the fighter is must both be on screen:\n{painted}"
        );
        assert!(
            painted.contains("AKTİF"),
            "frame 6 of a 5/3/2 move is inside its hitting window, and that is the one state a \
             fighting-game author is looking for:\n{painted}"
        );
        assert!(
            painted.contains("Hitstop: 2") && painted.contains("KİLİTLİ"),
            "the freeze counter and the lock it implies must be readable:\n{painted}"
        );
    }

    /// A neutral fighter says so rather than showing a stale move.
    #[test]
    fn the_fighter_section_says_when_there_is_no_move() {
        let mut world = World::new();
        let entity = world.spawn();
        world.add_component(entity, FighterController::new(1));

        let mut state = EditorState::default();
        let ctx = egui::Context::default();
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            draw_fighter_controller_section(ui, &world, entity, &mut state);
        });
        let painted = painted_text(&output).join("\n");
        output.drop_without_applying_deltas();

        assert!(
            painted.contains("nötr"),
            "a fighter with no active move must say so:\n{painted}"
        );
        assert!(
            !painted.contains("KİLİTLİ"),
            "and must not claim to be locked:\n{painted}"
        );
    }
}
