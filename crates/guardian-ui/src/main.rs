mod desktop;
mod theme;

use desktop::{notify_checkpoint_pending, DesktopTray, TrayAction};
use eframe::egui::{
    self, Align, Color32, FontId, Frame, Key, Layout, Margin, RichText, Rounding, Sense, Stroke,
    Vec2, ViewportCommand,
};
use guardian_core::{IncidentState, OperatingMode, ReviewDecision};
use guardian_daemon::{DaemonCommand, DaemonHandle, DaemonSnapshot, GuardianDaemon};
use guardian_storage::ErrorJournal;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use theme::Palette;

fn main() -> eframe::Result<()> {
    tracing_subscriber::fmt::init();
    ErrorJournal::install_panic_hook(default_error_journal_path());

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("REPO-GUARDIAN · 100% Rust")
            .with_inner_size([1360.0, 820.0])
            .with_min_inner_size([1024.0, 640.0]),
        ..Default::default()
    };

    eframe::run_native(
        "RepoGuardian",
        options,
        Box::new(|cc| {
            theme::apply_pure_black_theme(&cc.egui_ctx);
            Ok(Box::new(GuardianApp::new(cc.egui_ctx.clone())))
        }),
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BottomTab {
    Logs,
    Audit,
}

struct GuardianApp {
    _runtime: tokio::runtime::Runtime,
    daemon: DaemonHandle,
    tray: Option<DesktopTray>,
    notified_checkpoints: HashSet<String>,
    selected_idx: usize,
    bottom_tab: BottomTab,
    new_repo_input: String,
    manual_command: String,
    show_vault_modal: bool,
    token_input: String,
    show_remediate_modal: bool,
    remediate_repo_path: String,
    remediate_cmd: String,
    remediate_use_docker: bool,
    cpu_samples: Vec<f32>,
}

impl GuardianApp {
    fn new(ctx: egui::Context) -> Self {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .worker_threads(2)
            .build()
            .expect("falha ao criar runtime Tokio");

        let db_path = default_db_path();
        let repaint_cb: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            ctx.request_repaint();
        });

        let daemon = runtime
            .block_on(GuardianDaemon::start(Some(db_path), Some(repaint_cb)))
            .expect("falha ao iniciar guardian-daemon com SQLite WAL");

        let tray = DesktopTray::try_new();
        let cwd_str = std::env::current_dir()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|_| ".".into());

        let notified_checkpoints = daemon
            .snapshot()
            .incidents
            .into_iter()
            .filter(|i| i.state == IncidentState::WaitingReview)
            .map(|i| i.id)
            .collect();

        Self {
            _runtime: runtime,
            daemon,
            tray,
            notified_checkpoints,
            selected_idx: 0,
            bottom_tab: BottomTab::Logs,
            new_repo_input: String::new(),
            manual_command: "git status -sb".into(),
            show_vault_modal: false,
            token_input: String::new(),
            show_remediate_modal: false,
            remediate_repo_path: cwd_str,
            remediate_cmd: "cargo test".into(),
            remediate_use_docker: false,
            cpu_samples: vec![
                0.20, 0.26, 0.22, 0.38, 0.34, 0.56, 0.48, 0.68, 0.52, 0.72, 0.58, 0.44, 0.48, 0.42,
            ],
        }
    }

    fn process_tray_events(&mut self, ctx: &egui::Context, snap: &DaemonSnapshot) {
        let Some(action) = self.tray.as_ref().and_then(DesktopTray::poll_action) else {
            return;
        };

        match action {
            TrayAction::ShowWindow => {
                ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(ViewportCommand::Focus);
            }
            TrayAction::ToggleMode => {
                let next = match snap.mode {
                    OperatingMode::Autonomous => OperatingMode::Manual,
                    OperatingMode::Manual => OperatingMode::Autonomous,
                };
                self.daemon.send(DaemonCommand::SetMode(next));
            }
            TrayAction::TogglePause => self.daemon.send(DaemonCommand::TogglePause),
            TrayAction::PollNow => self.daemon.send(DaemonCommand::PollNow),
            TrayAction::Quit => {
                self.daemon.send(DaemonCommand::Shutdown);
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
        }
    }

    fn check_new_checkpoint_notifications(&mut self, snap: &DaemonSnapshot) {
        for inc in &snap.incidents {
            if inc.state == IncidentState::WaitingReview
                && self.notified_checkpoints.insert(inc.id.clone())
            {
                notify_checkpoint_pending(&inc.id, &inc.repo_name, inc.pr_number);
            }
        }
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context, snap: &DaemonSnapshot) {
        if ctx.wants_keyboard_input() {
            return;
        }
        ctx.input(|i| {
            if i.key_pressed(Key::M) {
                let next = match snap.mode {
                    OperatingMode::Autonomous => OperatingMode::Manual,
                    OperatingMode::Manual => OperatingMode::Autonomous,
                };
                self.daemon.send(DaemonCommand::SetMode(next));
            }
            if i.key_pressed(Key::Space) {
                self.daemon.send(DaemonCommand::TogglePause);
            }
            if i.key_pressed(Key::P) {
                self.daemon.send(DaemonCommand::PollNow);
            }
            if i.key_pressed(Key::R) {
                self.show_remediate_modal = !self.show_remediate_modal;
            }
            if i.key_pressed(Key::L) {
                self.bottom_tab = match self.bottom_tab {
                    BottomTab::Logs => BottomTab::Audit,
                    BottomTab::Audit => BottomTab::Logs,
                };
            }
            if i.key_pressed(Key::B) {
                open_file_in_os(&snap.error_journal_path);
            }
            if i.key_pressed(Key::S) {
                let repo_name = snap
                    .incidents
                    .get(self.selected_idx)
                    .map(|inc| inc.repo_name.clone())
                    .unwrap_or_else(|| "local/workspace".into());
                self.daemon.send(DaemonCommand::ScanLocalSecurity {
                    repo_name,
                    local_repo_path: PathBuf::from(self.remediate_repo_path.trim()),
                });
            }
            if i.key_pressed(Key::K) && i.modifiers.ctrl {
                self.show_vault_modal = !self.show_vault_modal;
            }
            if let Some(inc) = snap.incidents.get(self.selected_idx) {
                if inc.state == IncidentState::WaitingReview && snap.mode == OperatingMode::Autonomous {
                    if i.key_pressed(Key::A) {
                        self.daemon.send(DaemonCommand::DecideReview {
                            incident_id: inc.id.clone(),
                            decision: ReviewDecision::ApproveAndMerge,
                        });
                    }
                    if i.key_pressed(Key::X) {
                        self.daemon.send(DaemonCommand::DecideReview {
                            incident_id: inc.id.clone(),
                            decision: ReviewDecision::RejectPatch,
                        });
                    }
                }
            }
            if i.key_pressed(Key::J) && self.selected_idx + 1 < snap.incidents.len() {
                self.selected_idx += 1;
            }
            if i.key_pressed(Key::K) && !i.modifiers.ctrl && self.selected_idx > 0 {
                self.selected_idx -= 1;
            }
        });
    }
}

impl Drop for GuardianApp {
    fn drop(&mut self) {
        self.daemon.send(DaemonCommand::Shutdown);
    }
}

impl eframe::App for GuardianApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let snap = self.daemon.snapshot();
        if self.selected_idx >= snap.incidents.len() && !snap.incidents.is_empty() {
            self.selected_idx = snap.incidents.len() - 1;
        }
        self.process_tray_events(ctx, &snap);
        self.check_new_checkpoint_notifications(&snap);
        self.handle_shortcuts(ctx, &snap);

        // 1. Top Bar — altura fixa de 40px (nunca expande)
        egui::TopBottomPanel::top("top_bar")
            .exact_height(40.0)
            .frame(
                Frame::none()
                    .fill(Palette::BLACK)
                    .inner_margin(Margin::symmetric(14.0, 0.0))
                    .stroke(Stroke::new(1.0_f32, Palette::LINE)),
            )
            .show(ctx, |ui| {
                self.render_top_bar(ui, &snap);
            });

        // 2. Faixa do Ciclo Autônomo (8 etapas) — altura fixa de 84px
        egui::TopBottomPanel::top("cycle_strip")
            .exact_height(84.0)
            .frame(
                Frame::none()
                    .fill(Palette::BLACK_1)
                    .stroke(Stroke::new(1.0_f32, Palette::LINE)),
            )
            .show(ctx, |ui| {
                self.render_cycle_strip(ui, &snap);
            });

        // 3. Barra de atalhos inferior — altura fixa de 28px
        egui::TopBottomPanel::bottom("bottom_keys")
            .exact_height(28.0)
            .frame(
                Frame::none()
                    .fill(Palette::BLACK)
                    .inner_margin(Margin::symmetric(14.0, 0.0))
                    .stroke(Stroke::new(1.0_f32, Palette::LINE)),
            )
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    key_hint(ui, "[A]", "aprovar");
                    key_hint(ui, "[X]", "rejeitar");
                    key_hint(ui, "[M]", "manual");
                    key_hint(ui, "[R]", "remediar");
                    key_hint(ui, "[S]", "audit");
                    key_hint(ui, "[L]", "auditoria");
                    key_hint(ui, "[B]", &format!("bugs.md ({})", snap.recorded_errors_count));
                    key_hint(ui, "[P]", "poll");
                    key_hint(ui, "[CTRL+K]", "cofre");
                    key_hint(ui, "[SPACE]", if snap.paused { "retomar" } else { "pausar" });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let tray_tag = if self.tray.is_some() { "TRAY ON" } else { "NO TRAY" };
                        ui.label(
                            RichText::new(format!("100% RUST · EGUI · {tray_tag}"))
                                .size(10.5)
                                .color(Palette::GRAY_2),
                        );
                    });
                });
            });

        // 4. Coluna Esquerda: Incidentes + Repositórios
        egui::SidePanel::left("left_col")
            .resizable(false)
            .exact_width(290.0)
            .frame(
                Frame::none()
                    .fill(Palette::BLACK)
                    .stroke(Stroke::new(1.0_f32, Palette::LINE)),
            )
            .show(ctx, |ui| {
                self.render_left_column(ui, &snap);
            });

        // 5. Coluna Direita: Telemetria + Cofre + BYOS + Sparkline
        egui::SidePanel::right("right_col")
            .resizable(false)
            .exact_width(280.0)
            .frame(
                Frame::none()
                    .fill(Palette::BLACK)
                    .stroke(Stroke::new(1.0_f32, Palette::LINE)),
            )
            .show(ctx, |ui| {
                self.render_right_column(ui, &snap);
            });

        // 6. Painel Central: Checkpoint / Manual + Diff + Logs/Auditoria
        egui::CentralPanel::default()
            .frame(Frame::none().fill(Palette::BLACK))
            .show(ctx, |ui| {
                self.render_center_column(ui, &snap);
            });

        if self.show_vault_modal {
            self.render_vault_modal(ctx, &snap);
        }
        if self.show_remediate_modal {
            self.render_remediate_modal(ctx, &snap);
        }
    }
}

impl GuardianApp {
    fn render_top_bar(&mut self, ui: &mut egui::Ui, snap: &DaemonSnapshot) {
        let total_w = ui.available_width();
        let row_h = 38.0;
        let side_w = ((total_w - 236.0) / 2.0).max(160.0);

        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;

            // Esquerda: Marca
            ui.allocate_ui_with_layout(
                Vec2::new(side_w, row_h),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.label(
                        RichText::new("REPO-GUARDIAN")
                            .strong()
                            .size(12.5)
                            .color(Palette::WHITE),
                    );
                    ui.add_space(8.0);
                    ui.label(RichText::new("0.5.0-rs").size(11.0).color(Palette::GRAY_2));
                },
            );

            // Centro: Toggle [ ■ AUTÔNOMO | MANUAL ]
            ui.allocate_ui_with_layout(
                Vec2::new(236.0, row_h),
                Layout::centered_and_justified(egui::Direction::LeftToRight),
                |ui| {
                    Frame::none()
                        .fill(Palette::BLACK_1)
                        .stroke(Stroke::new(1.0_f32, Palette::LINE_HI))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 0.0;
                                let is_auto = snap.mode == OperatingMode::Autonomous;
                                if mode_button(ui, "AUTÔNOMO", is_auto).clicked() {
                                    self.daemon
                                        .send(DaemonCommand::SetMode(OperatingMode::Autonomous));
                                }
                                if mode_button(ui, "MANUAL", !is_auto).clicked() {
                                    self.daemon
                                        .send(DaemonCommand::SetMode(OperatingMode::Manual));
                                }
                            });
                        });
                },
            );

            // Direita: Metadados fixos na linha (sem expandir verticalmente!)
            ui.allocate_ui_with_layout(
                Vec2::new(side_w, row_h),
                Layout::right_to_left(Align::Center),
                |ui| {
                    let daemon_lbl = if snap.paused { "PAUSADO" } else { "ATIVO" };
                    ui.label(
                        RichText::new(format!(
                            "SQLITE:WAL · ETAG 304: {:.1}% · BYOS: $0 · {daemon_lbl}",
                            snap.etag_hit_rate_pct()
                        ))
                        .size(10.5)
                        .color(Palette::GRAY_1),
                    );
                },
            );
        });
    }

    fn render_cycle_strip(&self, ui: &mut egui::Ui, snap: &DaemonSnapshot) {
        let count_state = |st: IncidentState| {
            snap.incidents.iter().filter(|i| i.state == st).count()
        };
        let observed = snap.incidents.len();
        let waiting = count_state(IncidentState::WaitingReview);
        let merged = count_state(IncidentState::Merged);
        let validating = count_state(IncidentState::Validating);
        let pr_opened = count_state(IncidentState::PrOpened);

        let header = if snap.mode == OperatingMode::Autonomous {
            "CICLO AUTÔNOMO — TEMPO REAL · checkpoint obrigatório antes do merge"
        } else {
            "CICLO MANUAL — CONTROLE DIRETO · daemon pausado"
        };

        // Faixa de título (24px fixos)
        Frame::none()
            .fill(Palette::BLACK_1)
            .stroke(Stroke::new(0.5_f32, Palette::LINE))
            .inner_margin(Margin::symmetric(14.0, 4.0))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(RichText::new(header).size(10.0).color(Palette::GRAY_1));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!("SQLITE · {merged} MERGED · {waiting} REVISÃO"))
                                .size(10.0)
                                .color(Palette::GRAY_2),
                        );
                    });
                });
            });

        let stages = [
            ("01 OBSERVED", observed.to_string(), "ETag ativo", false, false),
            ("02 TRIAGED", observed.to_string(), "dedup ok", false, false),
            (
                "03 DIAGNOSING",
                count_state(IncidentState::Diagnosing).to_string(),
                "BYOS",
                false,
                false,
            ),
            (
                "04 PATCHING",
                count_state(IncidentState::Patching).to_string(),
                "max 3 tries",
                false,
                false,
            ),
            (
                "05 VALIDATING",
                validating.to_string(),
                "sandbox",
                validating > 0,
                false,
            ),
            (
                "06 PR_OPENED",
                pr_opened.to_string(),
                "CI check",
                pr_opened > 0,
                false,
            ),
            (
                "07 REVISÃO",
                waiting.to_string(),
                if waiting > 0 { "AGUARDANDO" } else { "OK" },
                waiting > 0,
                false,
            ),
            (
                "08 MERGE",
                merged.to_string(),
                if waiting > 0 { "pré-merge" } else { "CONCLUÍDO" },
                waiting == 0 && merged > 0,
                waiting > 0,
            ),
        ];

        let cell_w = (ui.available_width() / 8.0).floor();
        let cell_h = 56.0;

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            for (name, num, sub, active, muted) in stages {
                let bg = if active {
                    Palette::ACCENT_TINT
                } else {
                    Palette::BLACK_1
                };
                let border = if active { Palette::ACCENT } else { Palette::LINE };
                let fg_k = if active {
                    Palette::ACCENT
                } else if muted {
                    Palette::GRAY_2
                } else {
                    Palette::GRAY_1
                };
                let fg_v = if active {
                    Palette::ACCENT
                } else if muted {
                    Palette::GRAY_2
                } else {
                    Palette::WHITE
                };

                ui.allocate_ui(Vec2::new(cell_w, cell_h), |ui| {
                    Frame::none()
                        .fill(bg)
                        .stroke(Stroke::new(1.0_f32, border))
                        .inner_margin(Margin::symmetric(10.0, 7.0))
                        .show(ui, |ui| {
                            ui.set_min_size(Vec2::new(cell_w - 20.0, cell_h - 14.0));
                            ui.vertical(|ui| {
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(name).size(9.5).color(fg_k));
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        ui.label(RichText::new(num).strong().size(13.5).color(fg_v));
                                    });
                                });
                                ui.add_space(4.0);
                                ui.label(RichText::new(sub).size(9.5).color(Palette::GRAY_2));
                            });
                        });
                });
            }
        });
    }

    fn render_left_column(&mut self, ui: &mut egui::Ui, snap: &DaemonSnapshot) {
        ui.spacing_mut().item_spacing.y = 0.0;
        section_header(ui, "INCIDENTES", "j/k");

        let inc_h = (ui.available_height() - 210.0).max(160.0);
        egui::ScrollArea::vertical()
            .id_salt("inc_list")
            .max_height(inc_h)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for (idx, inc) in snap.incidents.iter().enumerate() {
                    let selected = idx == self.selected_idx;
                    let fill = if selected {
                        Palette::BLACK_2
                    } else {
                        Palette::BLACK
                    };
                    let stroke_col = if selected {
                        Palette::ACCENT
                    } else {
                        Palette::LINE
                    };
                    let resp = Frame::none()
                        .fill(fill)
                        .stroke(Stroke::new(if selected { 1.0_f32 } else { 0.5_f32 }, stroke_col))
                        .inner_margin(Margin::symmetric(12.0, 9.0))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(&inc.id).size(10.5).color(Palette::GRAY_1));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    let st_color = match inc.state {
                                        IncidentState::WaitingReview => Palette::ACCENT,
                                        IncidentState::Merged => Palette::WHITE,
                                        _ => Palette::GRAY_2,
                                    };
                                    ui.label(
                                        RichText::new(inc.state.as_str()).size(10.0).color(st_color),
                                    );
                                });
                            });
                            ui.add_space(2.0);
                            ui.label(RichText::new(&inc.title).size(11.5).color(Palette::WHITE));
                            ui.add_space(2.0);
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(&inc.repo_name)
                                        .size(10.0)
                                        .color(Palette::GRAY_2),
                                );
                                if let Some(pr) = inc.pr_number {
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        ui.label(
                                            RichText::new(format!("PR #{pr}"))
                                                .size(10.0)
                                                .color(Palette::GRAY_2),
                                        );
                                    });
                                }
                            });
                        })
                        .response
                        .interact(Sense::click());

                    if resp.clicked() {
                        self.selected_idx = idx;
                    }
                }
            });

        section_header(ui, "REPOSITÓRIOS", "[P] poll");
        Frame::none()
            .fill(Palette::BLACK_1)
            .inner_margin(Margin::symmetric(10.0, 7.0))
            .stroke(Stroke::new(0.5_f32, Palette::LINE))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut self.new_repo_input)
                            .hint_text("owner/repo")
                            .desired_width(ui.available_width() - 56.0),
                    );
                    let submitted = (resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)))
                        || action_button(ui, "+ADD", false).clicked();
                    if submitted && self.new_repo_input.contains('/') {
                        self.daemon.send(DaemonCommand::AddRepository {
                            full_name: self.new_repo_input.clone(),
                        });
                        self.new_repo_input.clear();
                    }
                });
            });

        egui::ScrollArea::vertical()
            .id_salt("repo_list")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for repo in &snap.repositories {
                    Frame::none()
                        .inner_margin(Margin::symmetric(12.0, 7.0))
                        .stroke(Stroke::new(0.5_f32, Palette::LINE))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(&repo.full_name)
                                        .size(10.5)
                                        .color(Palette::GRAY_1),
                                );
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if action_button(ui, "×", false).clicked() {
                                        self.daemon.send(DaemonCommand::RemoveRepository {
                                            repo_id: repo.id.clone(),
                                        });
                                    }
                                    ui.add_space(4.0);
                                    let code = repo
                                        .last_status_code
                                        .map(|c| c.to_string())
                                        .unwrap_or_else(|| "—".into());
                                    ui.label(
                                        RichText::new(format!(
                                            "{code} · {}s",
                                            repo.poll_interval_secs
                                        ))
                                        .size(10.5)
                                        .color(Palette::GRAY_2),
                                    );
                                });
                            });
                        });
                }
            });
    }

    fn render_center_column(&mut self, ui: &mut egui::Ui, snap: &DaemonSnapshot) {
        ui.spacing_mut().item_spacing.y = 0.0;
        let Some(inc) = snap.incidents.get(self.selected_idx) else {
            return;
        };

        // Faixa de Checkpoint Pré-Merge ou Modo Manual
        if snap.mode == OperatingMode::Autonomous {
            let is_waiting = inc.state == IncidentState::WaitingReview;
            Frame::none()
                .fill(if is_waiting {
                    Palette::ACCENT_TINT
                } else {
                    Palette::BLACK_1
                })
                .stroke(Stroke::new(
                    1.0_f32,
                    if is_waiting { Palette::ACCENT } else { Palette::LINE },
                ))
                .inner_margin(Margin::symmetric(14.0, 10.0))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let title = match inc.pr_number {
                        Some(pr) => format!("CHECKPOINT PRÉ-MERGE · PR #{pr}"),
                        None => format!("INCIDENTE {} · {}", inc.id, inc.state.as_str()),
                    };
                    ui.label(
                        RichText::new(title).strong().size(11.0).color(if is_waiting {
                            Palette::ACCENT
                        } else {
                            Palette::WHITE
                        }),
                    );
                    ui.add_space(3.0);
                    ui.label(
                        RichText::new(&snap.last_status_line)
                            .size(10.5)
                            .color(Palette::GRAY_1),
                    );
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        if is_waiting {
                            if action_button(ui, "[A] APROVAR E MERGE", true).clicked() {
                                self.daemon.send(DaemonCommand::DecideReview {
                                    incident_id: inc.id.clone(),
                                    decision: ReviewDecision::ApproveAndMerge,
                                });
                            }
                            if action_button(ui, "[X] REJEITAR", false).clicked() {
                                self.daemon.send(DaemonCommand::DecideReview {
                                    incident_id: inc.id.clone(),
                                    decision: ReviewDecision::RejectPatch,
                                });
                            }
                        } else {
                            ui.label(
                                RichText::new(format!("ESTADO: {}", inc.state.as_str()))
                                    .size(10.5)
                                    .color(Palette::GRAY_2),
                            );
                        }
                        if action_button(ui, "[M] MANUAL", false).clicked() {
                            self.daemon.send(DaemonCommand::DecideReview {
                                incident_id: inc.id.clone(),
                                decision: ReviewDecision::TakeOverManual,
                            });
                        }
                        if action_button(ui, "[R] REMEDIAR LOCAL", false).clicked() {
                            self.show_remediate_modal = true;
                        }
                    });
                });
        } else {
            Frame::none()
                .fill(Palette::BLACK_2)
                .stroke(Stroke::new(1.0_f32, Palette::WHITE))
                .inner_margin(Margin::symmetric(14.0, 10.0))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(
                        RichText::new("MODO MANUAL · DAEMON PAUSADO")
                            .strong()
                            .size(11.0)
                            .color(Palette::WHITE),
                    );
                    ui.add_space(3.0);
                    ui.label(
                        RichText::new("Console abaixo executa comandos reais no diretório do projeto.")
                            .size(10.5)
                            .color(Palette::GRAY_1),
                    );
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        if action_button(ui, "[A] MERGE MANUAL", true).clicked() {
                            self.daemon.send(DaemonCommand::DecideReview {
                                incident_id: inc.id.clone(),
                                decision: ReviewDecision::ApproveAndMerge,
                            });
                        }
                        if action_button(ui, "[P] POLL ETAG", false).clicked() {
                            self.daemon.send(DaemonCommand::PollNow);
                        }
                        if action_button(ui, "[R] REMEDIAR LOCAL", false).clicked() {
                            self.show_remediate_modal = true;
                        }
                    });
                });
        }

        let branch = inc.branch.as_deref().unwrap_or("sem branch");
        section_header(
            ui,
            &format!("{} · {} ({})", inc.id, branch, inc.risk.as_str()),
            inc.root_cause.as_deref().unwrap_or("—"),
        );

        let bottom_reserve = 205.0;
        let diff_h = (ui.available_height() - bottom_reserve).max(140.0);
        egui::ScrollArea::vertical()
            .id_salt("diff_area")
            .max_height(diff_h)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                Frame::none()
                    .inner_margin(Margin::symmetric(16.0, 12.0))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = 3.0;
                        for line in inc.diff_preview.as_deref().unwrap_or("").lines() {
                            let (color, bg) = if line.starts_with('+') {
                                (Palette::WHITE, Some(Palette::BLACK_2))
                            } else if line.starts_with('-') || line.starts_with("@@") {
                                (Palette::GRAY_2, None)
                            } else {
                                (Palette::GRAY_1, None)
                            };
                            let mut rt = RichText::new(line).size(12.0).color(color);
                            if let Some(fill) = bg {
                                rt = rt.background_color(fill);
                            }
                            ui.label(rt);
                        }
                    });
            });

        // Abas inferiores: Logs/Console vs Auditoria SQLite
        Frame::none()
            .fill(Palette::BLACK_1)
            .stroke(Stroke::new(1.0_f32, Palette::LINE))
            .inner_margin(Margin::symmetric(12.0, 5.0))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let logs_title = if snap.mode == OperatingMode::Autonomous {
                        "DAEMON & SANDBOX LOGS"
                    } else {
                        "CONSOLE MANUAL (SHELL)"
                    };
                    if tab_button(ui, logs_title, self.bottom_tab == BottomTab::Logs).clicked() {
                        self.bottom_tab = BottomTab::Logs;
                    }
                    let audit_lbl = format!("AUDITORIA SQLITE ({})", snap.audit_events.len());
                    if tab_button(ui, &audit_lbl, self.bottom_tab == BottomTab::Audit).clicked() {
                        self.bottom_tab = BottomTab::Audit;
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new("[L] alternar").size(10.0).color(Palette::GRAY_2));
                    });
                });
            });

        Frame::none()
            .fill(Palette::BLACK_1)
            .inner_margin(Margin::symmetric(14.0, 8.0))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                match self.bottom_tab {
                    BottomTab::Logs => {
                        let log_h = if snap.mode == OperatingMode::Manual {
                            110.0
                        } else {
                            146.0
                        };
                        egui::ScrollArea::vertical()
                            .id_salt("log_scroll")
                            .max_height(log_h)
                            .auto_shrink([false, false])
                            .stick_to_bottom(true)
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 3.0;
                                for entry in snap.logs.iter().rev().take(25).rev() {
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(&entry.timestamp)
                                                .size(10.5)
                                                .color(Palette::GRAY_2),
                                        );
                                        let lvl_color =
                                            if entry.level == "WAIT" || entry.level == "WARN" {
                                                Palette::ACCENT
                                            } else {
                                                Palette::WHITE
                                            };
                                        ui.label(
                                            RichText::new(&entry.level)
                                                .strong()
                                                .size(10.5)
                                                .color(lvl_color),
                                        );
                                        ui.label(
                                            RichText::new(&entry.message)
                                                .size(10.5)
                                                .color(Palette::GRAY_1),
                                        );
                                    });
                                }
                            });

                        if snap.mode == OperatingMode::Manual {
                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("$").strong().color(Palette::WHITE));
                                let resp = ui.add(
                                    egui::TextEdit::singleline(&mut self.manual_command)
                                        .desired_width(ui.available_width() - 68.0)
                                        .frame(true),
                                );
                                let run = (resp.lost_focus()
                                    && ui.input(|i| i.key_pressed(Key::Enter)))
                                    || action_button(ui, "RUN", false).clicked();
                                if run {
                                    let cwd = std::env::current_dir()
                                        .unwrap_or_else(|_| PathBuf::from("."));
                                    self.daemon.send(DaemonCommand::RunManualCommand {
                                        cwd,
                                        command: self.manual_command.clone(),
                                    });
                                }
                            });
                        }
                    }
                    BottomTab::Audit => {
                        egui::ScrollArea::vertical()
                            .id_salt("audit_scroll")
                            .max_height(146.0)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 3.0;
                                if snap.audit_events.is_empty() {
                                    ui.label(
                                        RichText::new("Nenhum evento de auditoria persistido ainda (aprove ou rejeite um checkpoint).")
                                            .size(10.5)
                                            .color(Palette::GRAY_2),
                                    );
                                }
                                for ev in &snap.audit_events {
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(
                                                ev.created_at.format("%H:%M:%S").to_string(),
                                            )
                                            .size(10.5)
                                            .color(Palette::GRAY_2),
                                        );
                                        ui.label(
                                            RichText::new(&ev.event_type)
                                                .strong()
                                                .size(10.5)
                                                .color(Palette::ACCENT),
                                        );
                                        ui.label(
                                            RichText::new(format!(
                                                "[{}] {} — {}",
                                                ev.actor, ev.incident_id, ev.message
                                            ))
                                            .size(10.5)
                                            .color(Palette::GRAY_1),
                                        );
                                    });
                                }
                            });
                    }
                }
            });
    }

    fn render_right_column(&mut self, ui: &mut egui::Ui, snap: &DaemonSnapshot) {
        ui.spacing_mut().item_spacing.y = 0.0;
        let half_w = (ui.available_width() / 2.0).floor();

        section_header(ui, "TELEMETRIA", "local");
        kpi_row(
            ui,
            half_w,
            ("ETAG 304", &format!("{:.1}%", snap.etag_hit_rate_pct())),
            ("REPOS", &snap.repositories.len().to_string()),
        );
        kpi_row(
            ui,
            half_w,
            ("INCIDENTES", &snap.incidents.len().to_string()),
            ("POLLS", &snap.etag_total_polls.to_string()),
        );

        section_header(ui, "COFRE & POLÍTICA", "keyring");
        Frame::none()
            .stroke(Stroke::new(0.5_f32, Palette::LINE))
            .inner_margin(Margin::symmetric(12.0, 9.0))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let (lbl, col) = if snap.has_github_token {
                        ("GH TOKEN: OK", Palette::WHITE)
                    } else {
                        ("GH TOKEN: AUSENTE", Palette::GRAY_2)
                    };
                    ui.label(RichText::new(lbl).size(10.5).color(col));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if action_button(ui, "COFRE", false).clicked() {
                            self.show_vault_modal = true;
                        }
                    });
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let (cp_lbl, cp_col) = if snap.require_review_before_merge {
                        ("PRÉ-MERGE: ON", Palette::ACCENT)
                    } else {
                        ("PRÉ-MERGE: AUTO", Palette::GRAY_1)
                    };
                    ui.label(RichText::new(cp_lbl).size(10.5).color(cp_col));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if action_button(ui, "ALTERNAR", false).clicked() {
                            self.daemon.send(DaemonCommand::ToggleRequireReview);
                        }
                    });
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("ERROS AUTO: {}", snap.recorded_errors_count))
                            .size(10.5)
                            .color(if snap.recorded_errors_count > 0 {
                                Palette::ACCENT
                            } else {
                                Palette::GRAY_2
                            }),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if action_button(ui, "BUGS.MD", false).clicked() {
                            open_file_in_os(&snap.error_journal_path);
                        }
                        ui.add_space(4.0);
                        if action_button(ui, "AUDIT", false).clicked() {
                            let repo_name = snap
                                .incidents
                                .get(self.selected_idx)
                                .map(|inc| inc.repo_name.clone())
                                .unwrap_or_else(|| "local/workspace".into());
                            self.daemon.send(DaemonCommand::ScanLocalSecurity {
                                repo_name,
                                local_repo_path: PathBuf::from(self.remediate_repo_path.trim()),
                            });
                        }
                    });
                });
            });

        section_header(ui, "ASSINATURAS BYOS", "sem api key");
        for acct in &snap.byos_accounts {
            Frame::none()
                .stroke(Stroke::new(0.5_f32, Palette::LINE))
                .inner_margin(Margin::symmetric(12.0, 9.0))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&acct.label).size(11.0).color(Palette::WHITE));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let (txt, col) = if acct.authenticated {
                                ("SESSÃO OK", Palette::ACCENT)
                            } else {
                                ("OFFLINE", Palette::GRAY_2)
                            };
                            ui.label(RichText::new(txt).size(10.0).color(col));
                        });
                    });
                    ui.add_space(2.0);
                    ui.label(
                        RichText::new(format!("{} · lock serial", acct.session_path))
                            .size(10.0)
                            .color(Palette::GRAY_2),
                    );
                });
        }

        section_header(ui, "CPU SANDBOX", "42%");
        Frame::none()
            .fill(Palette::BLACK_1)
            .inner_margin(Margin::symmetric(12.0, 10.0))
            .show(ui, |ui| {
                let (rect, _) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 44.0), Sense::hover());
                let painter = ui.painter_at(rect);
                if self.cpu_samples.len() >= 2 {
                    let step = rect.width() / (self.cpu_samples.len() - 1) as f32;
                    let points: Vec<egui::Pos2> = self
                        .cpu_samples
                        .iter()
                        .enumerate()
                        .map(|(i, v)| {
                            egui::pos2(
                                rect.left() + i as f32 * step,
                                rect.bottom() - v.clamp(0.0, 1.0) * rect.height(),
                            )
                        })
                        .collect();
                    painter.add(egui::Shape::line(
                        points,
                        Stroke::new(1.3_f32, Palette::WHITE),
                    ));
                }
            });
    }

    fn render_vault_modal(&mut self, ctx: &egui::Context, snap: &DaemonSnapshot) {
        egui::Window::new("COFRE GIT (KEYRING NATIVO)")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .frame(
                Frame::none()
                    .fill(Palette::BLACK_1)
                    .stroke(Stroke::new(1.0_f32, Palette::ACCENT))
                    .inner_margin(Margin::same(16.0)),
            )
            .show(ctx, |ui| {
                ui.set_width(380.0);
                ui.label(
                    RichText::new("Token salvo exclusivamente no cofre nativo do SO (nunca no SQLite).")
                        .size(10.5)
                        .color(Palette::GRAY_1),
                );
                ui.add_space(8.0);
                ui.add(
                    egui::TextEdit::singleline(&mut self.token_input)
                        .password(true)
                        .hint_text("ghp_... / github_pat_...")
                        .desired_width(f32::INFINITY),
                );
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if action_button(ui, "SALVAR NO COFRE", true).clicked() {
                        self.daemon
                            .send(DaemonCommand::SaveGitHubToken(self.token_input.clone()));
                        self.token_input.clear();
                        self.show_vault_modal = false;
                    }
                    if snap.has_github_token && action_button(ui, "REMOVER", false).clicked() {
                        self.daemon.send(DaemonCommand::ClearGitHubToken);
                        self.show_vault_modal = false;
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if action_button(ui, "FECHAR", false).clicked() {
                            self.show_vault_modal = false;
                        }
                    });
                });
            });
    }

    fn render_remediate_modal(&mut self, ctx: &egui::Context, snap: &DaemonSnapshot) {
        let selected_id = snap
            .incidents
            .get(self.selected_idx)
            .map(|i| i.id.clone())
            .unwrap_or_else(|| "#1042".into());

        egui::Window::new(format!("REMEDIAR INCIDENTE · {selected_id}"))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .frame(
                Frame::none()
                    .fill(Palette::BLACK_1)
                    .stroke(Stroke::new(1.0_f32, Palette::ACCENT))
                    .inner_margin(Margin::same(16.0)),
            )
            .show(ctx, |ui| {
                ui.set_width(420.0);
                ui.label(
                    RichText::new("Caminho local do repositório Git (cria worktree isolado em .rg/worktrees):")
                        .size(10.5)
                        .color(Palette::GRAY_1),
                );
                ui.add(
                    egui::TextEdit::singleline(&mut self.remediate_repo_path)
                        .desired_width(f32::INFINITY),
                );
                ui.add_space(8.0);
                ui.label(
                    RichText::new("Comando de validação no sandbox:")
                        .size(10.5)
                        .color(Palette::GRAY_1),
                );
                ui.add(
                    egui::TextEdit::singleline(&mut self.remediate_cmd)
                        .desired_width(f32::INFINITY),
                );
                ui.add_space(6.0);
                ui.checkbox(
                    &mut self.remediate_use_docker,
                    RichText::new("Isolar validação em container Docker (--network=none)")
                        .size(10.5)
                        .color(Palette::GRAY_1),
                );
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if action_button(ui, "EXECUTAR CICLO", true).clicked() {
                        let mut parts = self.remediate_cmd.split_whitespace();
                        let prog = parts.next().unwrap_or("cargo").to_owned();
                        let args: Vec<String> = parts.map(ToOwned::to_owned).collect();
                        self.daemon.send(DaemonCommand::RemediateIncident {
                            incident_id: selected_id.clone(),
                            local_repo_path: PathBuf::from(self.remediate_repo_path.trim()),
                            validation_program: prog,
                            validation_args: args,
                            use_docker: self.remediate_use_docker,
                        });
                        self.show_remediate_modal = false;
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if action_button(ui, "CANCELAR", false).clicked() {
                            self.show_remediate_modal = false;
                        }
                    });
                });
            });
    }
}

fn default_db_path() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("RepoGuardian").join("guardian.db")
}

fn default_error_journal_path() -> PathBuf {
    default_db_path()
        .parent()
        .map(|p| p.join("BUGS_AND_ERRORS.md"))
        .unwrap_or_else(|| PathBuf::from("BUGS_AND_ERRORS.md"))
}

fn open_file_in_os(path: &str) {
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("cmd")
            .args(["/C", "start", "", path])
            .spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(path).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = std::process::Command::new("xdg-open").arg(path).spawn();
    }
}

fn section_header(ui: &mut egui::Ui, title: &str, right: &str) {
    Frame::none()
        .fill(Palette::BLACK_1)
        .stroke(Stroke::new(1.0_f32, Palette::LINE))
        .inner_margin(Margin::symmetric(12.0, 5.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(title).strong().size(10.0).color(Palette::GRAY_1));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(RichText::new(right).size(10.0).color(Palette::GRAY_2));
                });
            });
        });
}

fn kpi_row(ui: &mut egui::Ui, half_w: f32, left: (&str, &str), right: (&str, &str)) {
    let row_h = 48.0;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        for (label, value) in [left, right] {
            ui.allocate_ui(Vec2::new(half_w, row_h), |ui| {
                Frame::none()
                    .fill(Palette::BLACK)
                    .stroke(Stroke::new(0.5_f32, Palette::LINE))
                    .inner_margin(Margin::symmetric(12.0, 8.0))
                    .show(ui, |ui| {
                        ui.set_min_size(Vec2::new(half_w - 24.0, row_h - 16.0));
                        ui.vertical(|ui| {
                            ui.label(RichText::new(label).size(9.5).color(Palette::GRAY_2));
                            ui.label(RichText::new(value).strong().size(14.5).color(Palette::WHITE));
                        });
                    });
            });
        }
    });
}

fn tab_button(ui: &mut egui::Ui, label: &str, active: bool) -> egui::Response {
    let btn = egui::Button::new(
        RichText::new(label)
            .font(FontId::monospace(10.0))
            .strong()
            .color(if active { Palette::WHITE } else { Palette::GRAY_2 }),
    )
    .fill(if active { Palette::BLACK_2 } else { Color32::TRANSPARENT })
    .stroke(Stroke::new(
        1.0_f32,
        if active { Palette::ACCENT } else { Color32::TRANSPARENT },
    ))
    .rounding(Rounding::ZERO);
    ui.add(btn)
}

fn mode_button(ui: &mut egui::Ui, label: &str, active: bool) -> egui::Response {
    let text = if active { format!("■ {label}") } else { label.into() };
    let btn = egui::Button::new(
        RichText::new(text)
            .font(FontId::monospace(10.5))
            .strong()
            .color(if active { Palette::WHITE } else { Palette::GRAY_2 }),
    )
    .fill(if active { Palette::BLACK_2 } else { Color32::TRANSPARENT })
    .stroke(Stroke::new(
        1.0_f32,
        if active { Palette::ACCENT } else { Color32::TRANSPARENT },
    ))
    .rounding(Rounding::ZERO);
    ui.add_sized([114.0, 24.0], btn)
}

fn action_button(ui: &mut egui::Ui, label: &str, primary: bool) -> egui::Response {
    let btn = egui::Button::new(
        RichText::new(label)
            .font(FontId::monospace(10.5))
            .strong()
            .color(if primary { Palette::BLACK } else { Palette::GRAY_1 }),
    )
    .fill(if primary { Palette::ACCENT } else { Color32::TRANSPARENT })
    .stroke(Stroke::new(
        1.0_f32,
        if primary { Palette::ACCENT } else { Palette::LINE_HI },
    ))
    .rounding(Rounding::ZERO);
    ui.add(btn)
}

fn key_hint(ui: &mut egui::Ui, key: &str, label: &str) {
    ui.label(RichText::new(key).strong().size(10.5).color(Palette::GRAY_1));
    ui.label(RichText::new(label).size(10.5).color(Palette::GRAY_2));
    ui.add_space(10.0);
}
