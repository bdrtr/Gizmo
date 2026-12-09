use crate::editor_state::EditorState;
use egui;
use gizmo_core::World;
use gizmo_physics_core::Collider;
use gizmo_physics_rigid::components::{BodyType, RigidBody, Velocity};

/// The velocity rows: linear and angular, editable while the simulation is stopped.
pub fn draw_velocity_section(
    ui: &mut egui::Ui,
    world: &World,
    entity_id: gizmo_core::entity::Entity,
    _state: &mut EditorState,
) {
    // SAFETY: editor UI runs single-threaded in the egui draw; no concurrent World access.
    let mut velocities = unsafe { world.query_unchecked::<&mut Velocity>() };
    // Set when any velocity field is dragged, so the body can be woken below.
    //
    // Without this the field is a lie: `PhysicsWorld::sync_bodies` drops a velocity written to a
    // sleeping dynamic body, so dragging X on a settled crate did nothing at all — and before that
    // guard existed it did something worse, banking the number until an unrelated event fired it.
    // The "Uyandır" button lower down is not a substitute: it is in a different collapsing
    // section, and nobody types a velocity expecting to then hunt for a second control.
    let mut velocity_edited = false;
    {
        if let Some(mut v) = velocities.get_mut(entity_id) {
            egui::CollapsingHeader::new(crate::theme::section_title("Velocity"))
                .default_open(true)
                .show(ui, |ui| {
                    ui.label("Doğrusal:");
                    ui.horizontal(|ui| {
                        velocity_edited |= ui
                            .add(
                                egui::DragValue::new(&mut v.linear.x)
                                    .speed(0.1)
                                    .prefix("X: "),
                            )
                            .changed();
                        velocity_edited |= ui
                            .add(
                                egui::DragValue::new(&mut v.linear.y)
                                    .speed(0.1)
                                    .prefix("Y: "),
                            )
                            .changed();
                        velocity_edited |= ui
                            .add(
                                egui::DragValue::new(&mut v.linear.z)
                                    .speed(0.1)
                                    .prefix("Z: "),
                            )
                            .changed();
                    });
                    ui.label("Açısal:");
                    ui.horizontal(|ui| {
                        velocity_edited |= ui
                            .add(
                                egui::DragValue::new(&mut v.angular.x)
                                    .speed(0.1)
                                    .prefix("X: "),
                            )
                            .changed();
                        velocity_edited |= ui
                            .add(
                                egui::DragValue::new(&mut v.angular.y)
                                    .speed(0.1)
                                    .prefix("Y: "),
                            )
                            .changed();
                        velocity_edited |= ui
                            .add(
                                egui::DragValue::new(&mut v.angular.z)
                                    .speed(0.1)
                                    .prefix("Z: "),
                            )
                            .changed();
                    });
                });
            ui.separator();
        }
    }

    // After the `Velocity` borrow is released, because this takes one on `RigidBody`.
    if velocity_edited {
        // SAFETY: same single-threaded egui draw as the borrow above, which has ended.
        let mut rigid_bodies = unsafe { world.query_unchecked::<&mut RigidBody>() };
        if let Some(mut rb) = rigid_bodies.get_mut(entity_id) {
            rb.wake_up();
        }
    }
}

/// The rigid-body rows: mass, damping, gravity, and the sleep state.
pub fn draw_rigidbody_section(
    ui: &mut egui::Ui,
    world: &World,
    entity_id: gizmo_core::entity::Entity,
    _state: &mut EditorState,
) {
    // SAFETY: editor UI runs single-threaded in the egui draw; no concurrent World access.
    let mut rigidbodies = unsafe { world.query_unchecked::<&mut RigidBody>() };
    {
        if let Some(mut rb) = rigidbodies.get_mut(entity_id) {
            egui::CollapsingHeader::new(crate::theme::section_title("RigidBody"))
                .default_open(true)
                .show(ui, |ui| {
                    // The prototype's headline segmented control, and the field had no UI at all:
                    // `RigidBody::body_type` decides whether the solver simulates the body, whether
                    // gravity applies, and whether it can sleep — and until now the only way to
                    // change it was in code.
                    ui.horizontal(|ui| {
                        ui.label("Tip:");
                        crate::theme::segmented(
                            ui,
                            &mut rb.body_type,
                            &[
                                (BodyType::Static, "Static"),
                                (BodyType::Dynamic, "Dynamic"),
                                (BodyType::Kinematic, "Kinematic"),
                            ],
                        );
                    });

                    ui.horizontal(|ui| {
                        ui.label("Kütle:");
                        ui.add(
                            egui::DragValue::new(&mut rb.mass)
                                .speed(0.5)
                                .range(0.0..=100000.0),
                        );
                    });
                    // Sekme (restitution) ve sürtünme (friction) artık cisimde
                    // DEĞİL, çarpışan collider'ların PhysicsMaterial'ında tutulur
                    // (temas başına birleştirilir) → o yüzden buradan kaldırıldı.
                    ui.checkbox(&mut rb.use_gravity, "Yerçekimi");
                    ui.checkbox(&mut rb.ccd_enabled, "CCD (Hızlı Obje)");

                    let status = if rb.is_sleeping {
                        "💤 Uyuyor"
                    } else {
                        "⚡ Aktif"
                    };
                    ui.label(format!("Durum: {}", status));

                    if rb.is_sleeping && ui.button("Uyandır").clicked() {
                        rb.wake_up();
                    }
                });
            ui.separator();
        }
    }
}

/// The collider rows: its shape's dimensions, its material and its layer.
pub fn draw_collider_section(
    ui: &mut egui::Ui,
    world: &World,
    entity_id: gizmo_core::entity::Entity,
    _state: &mut EditorState,
) {
    // SAFETY: editor UI runs single-threaded in the egui draw; no concurrent World access.
    let mut colliders = unsafe { world.query_unchecked::<&mut Collider>() };
    {
        if let Some(mut collider) = colliders.get_mut(entity_id) {
            egui::CollapsingHeader::new(crate::theme::section_title("Collider"))
                .default_open(true)
                .show(ui, |ui| {
                    // === IS TRIGGER ===
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut collider.is_trigger, "Trigger (Tetikleyici)");
                        ui.label(
                            egui::RichText::new("ℹ")
                                .weak()
                                .small(),
                        ).on_hover_text("Trigger açıkken fiziksel çarpışma olmaz,\nsadece giriş/çıkış olayları tetiklenir.\n(Kapı sensörü, checkpoint, alan hasarı vb.)");
                    });

                    if collider.is_trigger {
                        ui.label(
                            egui::RichText::new("⚡ Bu collider bir tetikleyicidir — fiziksel tepki vermez.")
                                .color(egui::Color32::from_rgb(240, 180, 50))
                                .small(),
                        );
                    }

                    ui.add_space(4.0);

                    // === ŞEKİL AYARLARI ===
                    match &mut collider.shape {
                        gizmo_physics_core::ColliderShape::Box(aabb) => {
                            ui.label("Şekil: Kutu (AABB)");
                            ui.horizontal(|ui| {
                                ui.label("Boyut:");
                                ui.add(
                                    egui::DragValue::new(&mut aabb.half_extents.x)
                                        .speed(0.1)
                                        .prefix("X: "),
                                );
                                ui.add(
                                    egui::DragValue::new(&mut aabb.half_extents.y)
                                        .speed(0.1)
                                        .prefix("Y: "),
                                );
                                ui.add(
                                    egui::DragValue::new(&mut aabb.half_extents.z)
                                        .speed(0.1)
                                        .prefix("Z: "),
                                );
                            });
                        }
                        gizmo_physics_core::ColliderShape::Sphere(sphere) => {
                            ui.label("Şekil: Küre (Sphere)");
                            ui.horizontal(|ui| {
                                ui.label("Yarıçap:");
                                ui.add(egui::DragValue::new(&mut sphere.radius).speed(0.1));
                            });
                        }
                        gizmo_physics_core::ColliderShape::Capsule(capsule) => {
                            ui.label("Şekil: Kapsül");
                            ui.horizontal(|ui| {
                                ui.label("Yarıçap:");
                                ui.add(egui::DragValue::new(&mut capsule.radius).speed(0.1));
                                ui.label("Y. Yükseklik:");
                                ui.add(egui::DragValue::new(&mut capsule.half_height).speed(0.1));
                            });
                        }
                        gizmo_physics_core::ColliderShape::Cylinder(cylinder) => {
                            ui.label("Şekil: Silindir");
                            ui.horizontal(|ui| {
                                ui.label("Yarıçap:");
                                ui.add(egui::DragValue::new(&mut cylinder.radius).speed(0.1));
                                ui.label("Y. Yükseklik:");
                                ui.add(egui::DragValue::new(&mut cylinder.half_height).speed(0.1));
                            });
                        }
                        gizmo_physics_core::ColliderShape::Cone(cone) => {
                            ui.label("Şekil: Koni");
                            ui.horizontal(|ui| {
                                ui.label("Taban yarıçapı:");
                                ui.add(egui::DragValue::new(&mut cone.radius).speed(0.1));
                                ui.label("Y. Yükseklik:");
                                ui.add(egui::DragValue::new(&mut cone.half_height).speed(0.1));
                            });
                        }
                        gizmo_physics_core::ColliderShape::Heightfield(hf) => {
                            // A summary, not the shape's `Debug`: the catch-all below would print
                            // every sample, and a terrain carries thousands of them.
                            ui.label("Şekil: Arazi (Heightfield)");
                            ui.label(format!(
                                "{}×{} örnek · hücre {:.2}×{:.2} m · yükseklik ×{:.2}",
                                hf.rows, hf.cols, hf.scale.x, hf.scale.z, hf.scale.y
                            ));
                        }
                        other => {
                            ui.label(
                                egui::RichText::new(format!("Şekil: {:?} (Sadece Okunur)", other))
                                    .color(egui::Color32::GRAY),
                            );
                        }
                    }


                });
            ui.separator();
        }
    }
}

/// The joint rows: what this entity is jointed to, and the limits of that joint.
pub fn draw_joint_section(
    ui: &mut egui::Ui,
    world: &World,
    entity_id: gizmo_core::entity::Entity,
    _state: &mut EditorState,
) {
    let physics_world_res =
        world.try_get_resource_mut::<gizmo_physics_rigid::world::PhysicsWorld>();
    if let Ok(mut physics_world) = physics_world_res {
        // Physics keys joints by body id (the opaque BodyHandle); map the selected
        // ECS entity into that handle space once for comparisons and construction.
        let body_id = gizmo_physics_rigid::BodyHandle::from_id(entity_id.id());
        let mut has_joints = false;
        for joint in &physics_world.joints {
            if joint.entity_a == body_id || joint.entity_b == body_id {
                has_joints = true;
                break;
            }
        }

        egui::CollapsingHeader::new(crate::theme::section_title("Joints (Fiziksel Bağlantılar)"))
            .default_open(has_joints)
            .show(ui, |ui| {
                let mut i = 0;
                while i < physics_world.joints.len() {
                    let mut remove_joint = false;
                    let joint = &mut physics_world.joints[i];

                    if joint.entity_a == body_id || joint.entity_b == body_id {
                        ui.group(|ui| {
                            ui.horizontal(|ui| {
                                ui.label(
                                    egui::RichText::new(format!("Tip: {}", joint.joint_type()))
                                        .strong(),
                                );
                                if ui
                                    .button(egui::RichText::new("🗑 Sil").color(egui::Color32::RED))
                                    .clicked()
                                {
                                    remove_joint = true;
                                }
                            });

                            let other_id = if joint.entity_a == body_id {
                                joint.entity_b.id()
                            } else {
                                joint.entity_a.id()
                            };
                            ui.label(format!("Bağlı Obje: [{}]", other_id));

                            ui.horizontal(|ui| {
                                ui.label("Kırılma Gücü:");
                                ui.add(egui::DragValue::new(&mut joint.break_force).speed(10.0));
                            });
                            ui.horizontal(|ui| {
                                ui.label("Kırılma Torku:");
                                ui.add(egui::DragValue::new(&mut joint.break_torque).speed(10.0));
                            });
                            ui.checkbox(&mut joint.collision_enabled, "Kendi Aralarında Çarpışma");

                            if joint.is_broken {
                                ui.label(
                                    egui::RichText::new("⚠️ BAĞLANTI KOPTU (BROKEN)")
                                        .color(egui::Color32::RED),
                                );
                            }

                            ui.separator();
                            match &mut joint.data {
                                gizmo_physics_rigid::joints::JointData::Fixed => {
                                    ui.label("Sabit bağlantı (ayarı yok)");
                                }
                                gizmo_physics_rigid::joints::JointData::Spring(spring) => {
                                    ui.horizontal(|ui| {
                                        ui.label("Sertlik:");
                                        ui.add(
                                            egui::DragValue::new(&mut spring.stiffness).speed(1.0),
                                        );
                                    });
                                    ui.horizontal(|ui| {
                                        ui.label("Sönümleme:");
                                        ui.add(
                                            egui::DragValue::new(&mut spring.damping).speed(0.1),
                                        );
                                    });
                                    ui.horizontal(|ui| {
                                        ui.label("Dinlenme Boyu:");
                                        ui.add(
                                            egui::DragValue::new(&mut spring.rest_length)
                                                .speed(0.1),
                                        );
                                    });
                                }
                                gizmo_physics_rigid::joints::JointData::Hinge(hinge) => {
                                    ui.horizontal(|ui| {
                                        ui.label("Eksen:");
                                        ui.add(egui::DragValue::new(&mut hinge.axis.x).speed(0.1));
                                        ui.add(egui::DragValue::new(&mut hinge.axis.y).speed(0.1));
                                        ui.add(egui::DragValue::new(&mut hinge.axis.z).speed(0.1));
                                    });
                                    ui.checkbox(&mut hinge.use_motor, "Motor Kullan");
                                    if hinge.use_motor {
                                        ui.horizontal(|ui| {
                                            ui.label("Hedef Hız:");
                                            ui.add(
                                                egui::DragValue::new(
                                                    &mut hinge.motor_target_velocity,
                                                )
                                                .speed(0.1),
                                            );
                                        });
                                        ui.horizontal(|ui| {
                                            ui.label("Maks Güç:");
                                            ui.add(
                                                egui::DragValue::new(&mut hinge.motor_max_force)
                                                    .speed(1.0),
                                            );
                                        });
                                    }
                                }
                                gizmo_physics_rigid::joints::JointData::Slider(slider) => {
                                    ui.horizontal(|ui| {
                                        ui.label("Eksen:");
                                        ui.add(egui::DragValue::new(&mut slider.axis.x).speed(0.1));
                                        ui.add(egui::DragValue::new(&mut slider.axis.y).speed(0.1));
                                        ui.add(egui::DragValue::new(&mut slider.axis.z).speed(0.1));
                                    });
                                    ui.checkbox(&mut slider.use_limits, "Limit Kullan");
                                    if slider.use_limits {
                                        ui.horizontal(|ui| {
                                            ui.label("Min:");
                                            ui.add(
                                                egui::DragValue::new(&mut slider.lower_limit)
                                                    .speed(0.1),
                                            );
                                        });
                                        ui.horizontal(|ui| {
                                            ui.label("Max:");
                                            ui.add(
                                                egui::DragValue::new(&mut slider.upper_limit)
                                                    .speed(0.1),
                                            );
                                        });
                                    }
                                }
                                gizmo_physics_rigid::joints::JointData::BallSocket(ball) => {
                                    ui.checkbox(&mut ball.use_cone_limit, "Koni Limiti Kullan");
                                    if ball.use_cone_limit {
                                        ui.horizontal(|ui| {
                                            ui.label("Açı (Radyan):");
                                            ui.add(
                                                egui::DragValue::new(&mut ball.cone_limit_angle)
                                                    .speed(0.01),
                                            );
                                        });
                                    }
                                }
                                _ => {
                                    ui.label("Desteklenmeyen bağlantı tipi");
                                }
                            }
                        });
                    }

                    if remove_joint {
                        physics_world.joints.remove(i);
                    } else {
                        i += 1;
                    }
                }

                ui.separator();
                ui.label("➕ Yeni Bağlantı Ekle");
                let target_id_str_id = ui.id().with("j_target");
                let joint_type_idx_id = ui.id().with("j_type");

                let mut target_id_str =
                    ui.data_mut(|d| d.get_temp::<String>(target_id_str_id).unwrap_or_default());
                let mut type_idx =
                    ui.data_mut(|d| d.get_temp::<usize>(joint_type_idx_id).unwrap_or(0));

                ui.horizontal(|ui| {
                    ui.label("Hedef Obje ID:");
                    ui.text_edit_singleline(&mut target_id_str);
                });

                egui::ComboBox::from_label("Bağlantı Tipi")
                    .selected_text(match type_idx {
                        0 => "Fixed (Sabit)",
                        1 => "Hinge (Menteşe)",
                        2 => "BallSocket (Küresel)",
                        3 => "Slider (Kızak)",
                        4 => "Spring (Yay)",
                        5 => "Distance/Rope (İp)",
                        _ => "Bilinmeyen",
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut type_idx, 0, "Fixed (Sabit)");
                        ui.selectable_value(&mut type_idx, 1, "Hinge (Menteşe)");
                        ui.selectable_value(&mut type_idx, 2, "BallSocket (Küresel)");
                        ui.selectable_value(&mut type_idx, 3, "Slider (Kızak)");
                        ui.selectable_value(&mut type_idx, 4, "Spring (Yay)");
                        ui.selectable_value(&mut type_idx, 5, "Distance/Rope (İp)");
                    });

                ui.data_mut(|d| d.insert_temp(target_id_str_id, target_id_str.clone()));
                ui.data_mut(|d| d.insert_temp(joint_type_idx_id, type_idx));

                if ui.button("Ekle").clicked() {
                    if let Ok(target_id) = target_id_str.parse::<u32>() {
                        let target_body = gizmo_physics_rigid::BodyHandle::from_id(target_id);
                        let new_joint = match type_idx {
                            0 => gizmo_physics_rigid::joints::Joint::fixed(
                                body_id,
                                target_body,
                                gizmo_math::Vec3::ZERO,
                                gizmo_math::Vec3::ZERO,
                            ),
                            1 => gizmo_physics_rigid::joints::Joint::hinge(
                                body_id,
                                target_body,
                                gizmo_math::Vec3::ZERO,
                                gizmo_math::Vec3::ZERO,
                                gizmo_math::Vec3::Y,
                            ),
                            2 => gizmo_physics_rigid::joints::Joint::ball_socket(
                                body_id,
                                target_body,
                                gizmo_math::Vec3::ZERO,
                                gizmo_math::Vec3::ZERO,
                            ),
                            3 => gizmo_physics_rigid::joints::Joint::slider(
                                body_id,
                                target_body,
                                gizmo_math::Vec3::ZERO,
                                gizmo_math::Vec3::ZERO,
                                gizmo_math::Vec3::Y,
                            ),
                            4 => gizmo_physics_rigid::joints::Joint::spring(
                                body_id,
                                target_body,
                                gizmo_math::Vec3::ZERO,
                                gizmo_math::Vec3::ZERO,
                                1.0,
                                10.0,
                                1.0,
                            ),
                            5 => gizmo_physics_rigid::joints::Joint::rope(
                                body_id,
                                target_body,
                                gizmo_math::Vec3::ZERO,
                                gizmo_math::Vec3::ZERO,
                                2.0,
                            ),
                            _ => gizmo_physics_rigid::joints::Joint::fixed(
                                body_id,
                                target_body,
                                gizmo_math::Vec3::ZERO,
                                gizmo_math::Vec3::ZERO,
                            ),
                        };
                        physics_world.joints.push(new_joint);
                    }
                }
            });
    }
}
