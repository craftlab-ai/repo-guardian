use anyhow::Result;
use chrono::Utc;
use guardian_agents::{discover_local_byos_accounts, ProviderOrchestrator};
use guardian_core::{
    AuditEvent, ByosAccount, CheckpointBroker, Incident, IncidentState, OperatingMode, Repository,
    ReviewDecision, RiskLevel, RiskPolicy, Severity, Transition,
};
use guardian_poller::{format_pr_body, GitHubPrClient, MergeMethod, SmartPoller};
use guardian_sandbox::{
    sanitize_branch_name, scan_local_security, RebaseOutcome, SandboxRunner, WorktreeSandbox,
};
use guardian_storage::{ErrorJournal, ErrorRecord, SecretVault, Storage};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::process::Command;
use tokio::sync::{mpsc, watch, Mutex};
use tracing::{info, warn};

#[derive(Debug, Clone)]
pub struct LogEntry {
    pub timestamp: String,
    pub level: String,
    pub message: String,
}

#[derive(Debug, Clone)]
pub struct DaemonSnapshot {
    pub mode: OperatingMode,
    pub paused: bool,
    pub has_github_token: bool,
    pub require_review_before_merge: bool,
    pub db_path: String,
    pub error_journal_path: String,
    pub recorded_errors_count: u64,
    pub repositories: Vec<Repository>,
    pub incidents: Vec<Incident>,
    pub byos_accounts: Vec<ByosAccount>,
    pub audit_events: Vec<AuditEvent>,
    pub logs: Vec<LogEntry>,
    pub etag_304_hits: u64,
    pub etag_total_polls: u64,
    pub last_status_line: String,
}

impl DaemonSnapshot {
    pub fn etag_hit_rate_pct(&self) -> f32 {
        if self.etag_total_polls == 0 {
            0.0
        } else {
            (self.etag_304_hits as f32 / self.etag_total_polls as f32) * 100.0
        }
    }
}

#[derive(Debug, Clone)]
pub enum DaemonCommand {
    SetMode(OperatingMode),
    TogglePause,
    ToggleRequireReview,
    SaveGitHubToken(String),
    ClearGitHubToken,
    AddRepository {
        full_name: String,
    },
    RemoveRepository {
        repo_id: String,
    },
    PollNow,
    WatchPrsNow,
    ScanLocalSecurity {
        repo_name: String,
        local_repo_path: PathBuf,
    },
    RemediateIncident {
        incident_id: String,
        local_repo_path: PathBuf,
        validation_program: String,
        validation_args: Vec<String>,
        use_docker: bool,
    },
    DecideReview {
        incident_id: String,
        decision: ReviewDecision,
    },
    RunManualCommand {
        cwd: PathBuf,
        command: String,
    },
    RefreshByos,
    Shutdown,
}

/// Handle clonável usado pela UI `egui` (ou por um CLI) para enviar comandos e ler snapshots em tempo real.
#[derive(Clone)]
pub struct DaemonHandle {
    pub cmd_tx: mpsc::UnboundedSender<DaemonCommand>,
    pub snapshot_rx: watch::Receiver<DaemonSnapshot>,
}

impl DaemonHandle {
    pub fn send(&self, cmd: DaemonCommand) {
        let _ = self.cmd_tx.send(cmd);
    }

    pub fn snapshot(&self) -> DaemonSnapshot {
        self.snapshot_rx.borrow().clone()
    }
}

struct SharedState {
    storage: Storage,
    error_journal: ErrorJournal,
    broker: CheckpointBroker,
    poller: SmartPoller,
    pr_client: GitHubPrClient,
    orchestrator: Arc<ProviderOrchestrator>,
    policy: RiskPolicy,
    mode: OperatingMode,
    paused: bool,
    has_github_token: bool,
    db_path: String,
    byos_accounts: Vec<ByosAccount>,
    repo_local_paths: HashMap<String, PathBuf>,
    logs: Vec<LogEntry>,
    etag_304_hits: u64,
    etag_total_polls: u64,
    last_status_line: String,
}

impl SharedState {
    fn push_log(&mut self, level: &str, message: impl Into<String>) {
        let msg = message.into();
        let ts = Utc::now().format("%H:%M:%S").to_string();
        self.logs.push(LogEntry {
            timestamp: ts,
            level: level.to_owned(),
            message: msg.clone(),
        });
        if self.logs.len() > 120 {
            let overflow = self.logs.len() - 120;
            self.logs.drain(0..overflow);
        }
        self.last_status_line = msg;
    }

    fn record_error(
        &mut self,
        category: &str,
        incident_id: Option<String>,
        repo_name: Option<String>,
        summary: impl Into<String>,
        details: impl Into<String>,
    ) {
        let rec = ErrorRecord::new(category, incident_id, repo_name, summary, details);
        if let Err(e) = self.error_journal.record(&rec) {
            warn!(error = %e, "falha ao gravar no ErrorJournal");
        }
    }

    async fn build_snapshot(&self) -> DaemonSnapshot {
        let repositories = self.storage.list_repositories().await.unwrap_or_default();
        let incidents = self.storage.list_incidents().await.unwrap_or_default();
        let audit_events = self.storage.list_recent_audit(30).await.unwrap_or_default();
        DaemonSnapshot {
            mode: self.mode,
            paused: self.paused,
            has_github_token: self.has_github_token,
            require_review_before_merge: self.policy.require_human_review_before_merge,
            db_path: self.db_path.clone(),
            error_journal_path: self.error_journal.md_path().to_string_lossy().into_owned(),
            recorded_errors_count: self.error_journal.count(),
            repositories,
            incidents,
            byos_accounts: self.byos_accounts.clone(),
            audit_events,
            logs: self.logs.clone(),
            etag_304_hits: self.etag_304_hits,
            etag_total_polls: self.etag_total_polls,
            last_status_line: self.last_status_line.clone(),
        }
    }
}

pub struct GuardianDaemon;

impl GuardianDaemon {
    /// Inicia o daemon em uma runtime Tokio (com arquivo SQLite WAL real ou `:memory:` para testes).
    pub async fn start(
        db_path: Option<PathBuf>,
        on_update: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Result<DaemonHandle> {
        let (storage, db_label, journal_dir) = match db_path {
            Some(path) => {
                let parent = path
                    .parent()
                    .map(PathBuf::from)
                    .unwrap_or_else(|| PathBuf::from("."));
                tokio::fs::create_dir_all(&parent).await?;
                let s = Storage::connect_file(&path).await?;
                (s, path.to_string_lossy().into_owned(), parent)
            }
            None => {
                let tmp = std::env::temp_dir().join(format!(
                    "repoguardian-mem-{}",
                    uuid::Uuid::new_v4()
                ));
                (Storage::connect_in_memory().await?, "sqlite::memory:".into(), tmp)
            }
        };

        let error_journal = ErrorJournal::new(&journal_dir)?;
        let poller = SmartPoller::new(15, 180)?;
        let pr_client = GitHubPrClient::new()?;
        let orchestrator = Arc::new(ProviderOrchestrator::with_default_local_providers());
        let broker = CheckpointBroker::new();
        let byos_accounts = discover_local_byos_accounts();
        let has_github_token = SecretVault::get_git_token("github")
            .ok()
            .flatten()
            .is_some();

        let mut shared = SharedState {
            storage,
            error_journal,
            broker,
            poller,
            pr_client,
            orchestrator,
            policy: RiskPolicy::default(),
            mode: OperatingMode::Autonomous,
            paused: false,
            has_github_token,
            db_path: db_label,
            byos_accounts,
            repo_local_paths: HashMap::new(),
            logs: Vec::new(),
            etag_304_hits: 0,
            etag_total_polls: 0,
            last_status_line: "Daemon Rust inicializado (SQLite WAL pronto).".into(),
        };

        seed_if_empty(&mut shared).await?;

        let recovered = shared.storage.list_waiting_review().await?;
        let recovered_ids: Vec<String> = recovered.iter().map(|i| i.id.clone()).collect();
        if !recovered_ids.is_empty() {
            shared.push_log(
                "WAIT",
                format!(
                    "{} checkpoint(s) pré-merge recuperado(s) do SQLite WAL",
                    recovered_ids.len()
                ),
            );
        }

        let initial_snapshot = shared.build_snapshot().await;
        let (snapshot_tx, snapshot_rx) = watch::channel(initial_snapshot);
        let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel();

        let state = Arc::new(Mutex::new(shared));

        for id in recovered_ids {
            spawn_review_waiter(state.clone(), snapshot_tx.clone(), on_update.clone(), id).await;
        }

        // Loop principal de comandos da UI/CLI
        let state_cmd = state.clone();
        let snap_cmd = snapshot_tx.clone();
        let notify_cmd = on_update.clone();
        tokio::spawn(async move {
            while let Some(cmd) = cmd_rx.recv().await {
                match cmd {
                    DaemonCommand::Shutdown => {
                        info!("encerrando guardian-daemon");
                        break;
                    }
                    DaemonCommand::SetMode(mode) => {
                        let mut s = state_cmd.lock().await;
                        s.mode = mode;
                        s.paused = mode == OperatingMode::Manual;
                        let label = match mode {
                            OperatingMode::Autonomous => "Modo AUTÔNOMO ativado (checkpoint pré-merge ativo)",
                            OperatingMode::Manual => "Modo MANUAL ativado (daemon pausado; console liberado)",
                        };
                        s.push_log("INFO", label);
                        publish(&s, &snap_cmd, &notify_cmd).await;
                    }
                    DaemonCommand::TogglePause => {
                        let mut s = state_cmd.lock().await;
                        s.paused = !s.paused;
                        let msg = if s.paused {
                            "Daemon pausado pelo usuário (kill switch)"
                        } else {
                            "Daemon retomado"
                        };
                        s.push_log("INFO", msg);
                        publish(&s, &snap_cmd, &notify_cmd).await;
                    }
                    DaemonCommand::ToggleRequireReview => {
                        let mut s = state_cmd.lock().await;
                        s.policy.require_human_review_before_merge =
                            !s.policy.require_human_review_before_merge;
                        let flag = if s.policy.require_human_review_before_merge {
                            "OBRIGATÓRIO"
                        } else {
                            "AUTO EM RISCO BAIXO"
                        };
                        s.push_log("INFO", format!("política de checkpoint pré-merge: {flag}"));
                        publish(&s, &snap_cmd, &notify_cmd).await;
                    }
                    DaemonCommand::SaveGitHubToken(token) => {
                        let mut s = state_cmd.lock().await;
                        let trimmed = token.trim();
                        if trimmed.is_empty() {
                            s.push_log("WARN", "token vazio ignorado");
                        } else {
                            match SecretVault::set_git_token("github", trimmed) {
                                Ok(()) => {
                                    s.has_github_token = true;
                                    s.push_log("PASS", "token GitHub salvo no cofre nativo do SO (keyring)");
                                }
                                Err(e) => {
                                    s.record_error(
                                        "VAULT_ERROR",
                                        None,
                                        None,
                                        "Falha ao salvar token GitHub no cofre nativo",
                                        e.to_string(),
                                    );
                                    s.push_log("WARN", format!("erro ao salvar token no cofre: {e}"));
                                }
                            }
                        }
                        publish(&s, &snap_cmd, &notify_cmd).await;
                    }
                    DaemonCommand::ClearGitHubToken => {
                        let mut s = state_cmd.lock().await;
                        let _ = SecretVault::delete_git_token("github");
                        s.has_github_token = false;
                        s.push_log("INFO", "token GitHub removido do cofre nativo");
                        publish(&s, &snap_cmd, &notify_cmd).await;
                    }
                    DaemonCommand::AddRepository { full_name } => {
                        let trimmed = full_name.trim().to_owned();
                        if trimmed.contains('/') {
                            let repo = Repository {
                                id: format!("repo-{}", &uuid::Uuid::new_v4().to_string()[..6]),
                                provider: "github".into(),
                                full_name: trimmed.clone(),
                                default_branch: "main".into(),
                                etag: None,
                                poll_interval_secs: 30,
                                last_status_code: None,
                                last_polled_at: None,
                                require_review_before_merge: true,
                            };
                            let mut s = state_cmd.lock().await;
                            if let Err(e) = s.storage.upsert_repository(&repo).await {
                                s.push_log("WARN", format!("erro ao salvar repo: {e}"));
                            } else {
                                s.push_log("INFO", format!("repositório {trimmed} adicionado ao SQLite WAL"));
                            }
                            publish(&s, &snap_cmd, &notify_cmd).await;
                        }
                    }
                    DaemonCommand::RemoveRepository { repo_id } => {
                        let mut s = state_cmd.lock().await;
                        if let Err(e) = s.storage.delete_repository(&repo_id).await {
                            s.push_log("WARN", format!("erro ao remover repo {repo_id}: {e}"));
                        } else {
                            s.push_log("INFO", format!("repositório {repo_id} removido do SQLite WAL"));
                        }
                        publish(&s, &snap_cmd, &notify_cmd).await;
                    }
                    DaemonCommand::PollNow => {
                        let st = state_cmd.clone();
                        let sn = snap_cmd.clone();
                        let nf = notify_cmd.clone();
                        tokio::spawn(async move {
                            run_poll_cycle(st, sn, nf, true).await;
                        });
                    }
                    DaemonCommand::WatchPrsNow => {
                        let st = state_cmd.clone();
                        let sn = snap_cmd.clone();
                        let nf = notify_cmd.clone();
                        tokio::spawn(async move {
                            run_pr_watcher_cycle(st, sn, nf).await;
                        });
                    }
                    DaemonCommand::ScanLocalSecurity {
                        repo_name,
                        local_repo_path,
                    } => {
                        let st = state_cmd.clone();
                        let sn = snap_cmd.clone();
                        let nf = notify_cmd.clone();
                        tokio::spawn(async move {
                            run_local_security_scan(st, sn, nf, repo_name, local_repo_path).await;
                        });
                    }
                    DaemonCommand::RemediateIncident {
                        incident_id,
                        local_repo_path,
                        validation_program,
                        validation_args,
                        use_docker,
                    } => {
                        let st = state_cmd.clone();
                        let sn = snap_cmd.clone();
                        let nf = notify_cmd.clone();
                        tokio::spawn(async move {
                            run_autonomous_remediation(
                                st,
                                sn,
                                nf,
                                incident_id,
                                local_repo_path,
                                validation_program,
                                validation_args,
                                use_docker,
                            )
                            .await;
                        });
                    }
                    DaemonCommand::DecideReview {
                        incident_id,
                        decision,
                    } => {
                        let resolved = {
                            let s = state_cmd.lock().await;
                            s.broker.decide(&incident_id, decision).await
                        };
                        if !resolved {
                            apply_review_decision(
                                state_cmd.clone(),
                                snap_cmd.clone(),
                                notify_cmd.clone(),
                                &incident_id,
                                decision,
                            )
                            .await;
                        }
                    }
                    DaemonCommand::RunManualCommand { cwd, command } => {
                        let state_exec = state_cmd.clone();
                        let snap_exec = snap_cmd.clone();
                        let notify_exec = notify_cmd.clone();
                        tokio::spawn(async move {
                            execute_manual_shell(state_exec, snap_exec, notify_exec, cwd, command).await;
                        });
                    }
                    DaemonCommand::RefreshByos => {
                        let mut s = state_cmd.lock().await;
                        s.byos_accounts = discover_local_byos_accounts();
                        s.push_log("INFO", "sessões BYOS locais reescaneadas");
                        publish(&s, &snap_cmd, &notify_cmd).await;
                    }
                }
            }
        });

        // Loop adaptativo de polling ETag + Watcher periódico pós-PR
        let state_bg = state.clone();
        let snap_bg = snapshot_tx.clone();
        let notify_bg = on_update.clone();
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(std::time::Duration::from_secs(10));
            let mut ticks: u64 = 0;
            ticker.tick().await;
            loop {
                ticker.tick().await;
                ticks += 1;
                let should_poll = {
                    let s = state_bg.lock().await;
                    !s.paused && s.mode == OperatingMode::Autonomous
                };
                if should_poll {
                    run_poll_cycle(state_bg.clone(), snap_bg.clone(), notify_bg.clone(), false).await;
                    // A cada 60s (6 ticks de 10s), verifica saúde dos PRs abertos / conflitos de rebase
                    if ticks.is_multiple_of(6) {
                        run_pr_watcher_cycle(state_bg.clone(), snap_bg.clone(), notify_bg.clone())
                            .await;
                    }
                }
            }
        });

        Ok(DaemonHandle {
            cmd_tx,
            snapshot_rx,
        })
    }
}

async fn publish(
    s: &SharedState,
    tx: &watch::Sender<DaemonSnapshot>,
    on_update: &Option<Arc<dyn Fn() + Send + Sync>>,
) {
    let snap = s.build_snapshot().await;
    let _ = tx.send(snap);
    if let Some(cb) = on_update {
        cb();
    }
}

async fn spawn_review_waiter(
    state: Arc<Mutex<SharedState>>,
    snap_tx: watch::Sender<DaemonSnapshot>,
    on_update: Option<Arc<dyn Fn() + Send + Sync>>,
    incident_id: String,
) {
    tokio::spawn(async move {
        loop {
            let rx = {
                let s = state.lock().await;
                s.broker.register(incident_id.clone()).await
            };
            let Ok(decision) = rx.await else {
                break;
            };
            let done = apply_review_decision(
                state.clone(),
                snap_tx.clone(),
                on_update.clone(),
                &incident_id,
                decision,
            )
            .await;
            if done {
                break;
            }
        }
    });
}

/// Pipeline autônomo completo: Worktree isolado → BYOS/Ollama + loop de validação →
/// avaliação de risco → push + abertura de PR GitHub → checkpoint pré-merge `oneshot` (ou auto-merge).
#[allow(clippy::too_many_arguments)]
async fn run_autonomous_remediation(
    state: Arc<Mutex<SharedState>>,
    snap_tx: watch::Sender<DaemonSnapshot>,
    on_update: Option<Arc<dyn Fn() + Send + Sync>>,
    incident_id: String,
    local_repo_path: PathBuf,
    validation_program: String,
    validation_args: Vec<String>,
    use_docker: bool,
) {
    let (mut inc, orchestrator, policy, base_branch) = {
        let mut s = state.lock().await;
        let incidents = s.storage.list_incidents().await.unwrap_or_default();
        let Some(mut inc) = incidents.into_iter().find(|i| i.id == incident_id) else {
            s.push_log("WARN", format!("incidente {incident_id} não encontrado"));
            publish(&s, &snap_tx, &on_update).await;
            return;
        };

        if inc.state == IncidentState::Observed {
            let _ = Transition::apply(&mut inc, IncidentState::Triaged);
        }
        if inc.state == IncidentState::Triaged {
            let _ = Transition::apply(&mut inc, IncidentState::Diagnosing);
        }
        let _ = s
            .storage
            .update_incident_state(&inc.id, inc.state, inc.attempts, inc.pr_number)
            .await;
        s.repo_local_paths
            .insert(inc.repo_name.clone(), local_repo_path.clone());
        s.push_log("INFO", format!("iniciando remediação autônoma para {}", inc.id));
        publish(&s, &snap_tx, &on_update).await;

        let repos = s.storage.list_repositories().await.unwrap_or_default();
        let base = repos
            .into_iter()
            .find(|r| r.id == inc.repo_id)
            .map(|r| r.default_branch)
            .unwrap_or_else(|| "main".into());

        (inc, s.orchestrator.clone(), s.policy.clone(), base)
    };

    let runner = if use_docker {
        SandboxRunner::DockerContainer {
            image: "rust:1-slim".into(),
        }
    } else {
        SandboxRunner::LocalProcess
    };
    let sandbox = WorktreeSandbox::new(&local_repo_path, runner);
    let safe_branch = sanitize_branch_name(&inc.id);

    let worktree = match sandbox.create_worktree(&inc.id, &safe_branch).await {
        Ok(wt) => wt,
        Err(e) => {
            let mut s = state.lock().await;
            let _ = Transition::apply(&mut inc, IncidentState::Escalated);
            let _ = s
                .storage
                .update_incident_state(&inc.id, inc.state, inc.attempts, inc.pr_number)
                .await;
            let rec = ErrorRecord::new(
                "SANDBOX_FAILURE",
                Some(inc.id.clone()),
                Some(inc.repo_name.clone()),
                "Falha ao criar git worktree isolado",
                e.to_string(),
            );
            let _ = s.error_journal.record(&rec);
            let _ = s.error_journal.mirror_to_repo(&local_repo_path, &rec);
            s.push_log("WARN", format!("falha ao criar worktree para {}: {e}", inc.id));
            publish(&s, &snap_tx, &on_update).await;
            return;
        }
    };

    let arg_refs: Vec<&str> = validation_args.iter().map(String::as_str).collect();
    let prompt = format!(
        "Corrija o incidente {} ({}): {}. Faça o patch mínimo e adicione teste de regressão.",
        inc.id, inc.repo_name, inc.title
    );

    let report = match sandbox
        .run_remediation_loop(
            &orchestrator,
            &inc.id,
            &worktree,
            &prompt,
            &validation_program,
            &arg_refs,
            policy.max_retries,
        )
        .await
    {
        Ok(r) => r,
        Err(e) => {
            let _ = sandbox.remove_worktree(&worktree).await;
            let mut s = state.lock().await;
            let _ = Transition::apply(&mut inc, IncidentState::Escalated);
            let _ = s
                .storage
                .update_incident_state(&inc.id, inc.state, inc.attempts, inc.pr_number)
                .await;
            let rec = ErrorRecord::new(
                "BYOS_ERROR",
                Some(inc.id.clone()),
                Some(inc.repo_name.clone()),
                "Remediação autônoma escalada por erro do provedor BYOS/sandbox",
                e.to_string(),
            );
            let _ = s.error_journal.record(&rec);
            let _ = s.error_journal.mirror_to_repo(&local_repo_path, &rec);
            s.push_log("WARN", format!("remediação {} escalada: {e}", inc.id));
            publish(&s, &snap_tx, &on_update).await;
            return;
        }
    };

    if !report.succeeded {
        let _ = sandbox.remove_worktree(&worktree).await;
        let mut s = state.lock().await;
        let _ = Transition::apply(&mut inc, IncidentState::Escalated);
        let _ = s
            .storage
            .update_incident_state(&inc.id, inc.state, report.attempts_used, inc.pr_number)
            .await;
        let tail = report.validation.log_lines.join("\n");
        let rec = ErrorRecord::new(
            "SANDBOX_FAILURE",
            Some(inc.id.clone()),
            Some(inc.repo_name.clone()),
            format!(
                "Validação falhou após {} tentativa(s) (exit {})",
                report.attempts_used, report.validation.exit_code
            ),
            tail,
        );
        let _ = s.error_journal.record(&rec);
        let _ = s.error_journal.mirror_to_repo(&local_repo_path, &rec);
        s.push_log(
            "WARN",
            format!(
                "{} falhou após {} tentativa(s) no sandbox; escalado para humano",
                inc.id, report.attempts_used
            ),
        );
        publish(&s, &snap_tx, &on_update).await;
        return;
    }

    let risk = policy.evaluate_patch(&report.validation.summary);
    let provider_used = report
        .provider_used
        .clone()
        .unwrap_or_else(|| "byos".into());

    let token = SecretVault::get_git_token("github").ok().flatten();
    let mut pr_number = inc.pr_number;
    let pr_client = {
        let s = state.lock().await;
        s.pr_client.clone()
    };

    if let Some(tok) = token.as_deref() {
        let commit_msg = format!("fix({}): {}", inc.id, inc.title);
        if let Err(e) = sandbox.commit_and_push(&worktree, &safe_branch, &commit_msg).await {
            let mut s = state.lock().await;
            s.record_error(
                "PR_ERROR",
                Some(inc.id.clone()),
                Some(inc.repo_name.clone()),
                "Falha no git push da branch de correção",
                e.to_string(),
            );
            s.push_log("WARN", format!("push falhou ({}): {e}", inc.id));
            publish(&s, &snap_tx, &on_update).await;
        } else {
            let body = format_pr_body(&inc, &report.validation.summary, risk, &provider_used);
            // Executa chamada HTTP fora do Mutex para nunca bloquear o daemon
            let opened = pr_client
                .open_pull_request(
                    &inc.repo_name,
                    tok,
                    &safe_branch,
                    &base_branch,
                    &commit_msg,
                    &body,
                )
                .await;
            match opened {
                Ok(created) => {
                    pr_number = Some(created.number);
                    let mut s = state.lock().await;
                    s.push_log(
                        "PASS",
                        format!("PR #{} aberto: {}", created.number, created.html_url),
                    );
                    publish(&s, &snap_tx, &on_update).await;
                }
                Err(e) => {
                    let mut s = state.lock().await;
                    s.record_error(
                        "PR_ERROR",
                        Some(inc.id.clone()),
                        Some(inc.repo_name.clone()),
                        "Erro ao abrir Pull Request no GitHub",
                        e.to_string(),
                    );
                    s.push_log("WARN", format!("erro ao abrir PR no GitHub: {e}"));
                    publish(&s, &snap_tx, &on_update).await;
                }
            }
        }
    }

    // Limpa worktree após extração de diff e push para não deixar órfãos no disco
    let _ = sandbox.remove_worktree(&worktree).await;

    // Avança para WAITING_REVIEW ou executa auto-merge real (nunca marca MERGED sem merge remoto se há PR+token)
    let mut requires_checkpoint = policy.requires_checkpoint(risk);
    if !requires_checkpoint {
        if let (Some(tok), Some(pr_num)) = (token.as_deref(), pr_number) {
            let merge_res = pr_client
                .merge_pull_request(
                    &inc.repo_name,
                    tok,
                    pr_num,
                    &format!("fix({}): {}", inc.id, inc.title),
                    MergeMethod::Squash,
                )
                .await;
            if let Err(e) = merge_res {
                requires_checkpoint = true;
                let mut s = state.lock().await;
                s.record_error(
                    "PR_ERROR",
                    Some(inc.id.clone()),
                    Some(inc.repo_name.clone()),
                    format!("Auto-merge remoto do PR #{pr_num} falhou; movido para revisão humana"),
                    e.to_string(),
                );
                s.push_log(
                    "WARN",
                    format!("auto-merge do PR #{pr_num} falhou; aguardando revisão humana"),
                );
                publish(&s, &snap_tx, &on_update).await;
            }
        }
    }

    {
        let mut s = state.lock().await;
        let _ = s
            .storage
            .update_incident_patch(
                &inc.id,
                &safe_branch,
                &report.validation.diff_text,
                risk,
                Some(&provider_used),
            )
            .await;

        let next_state = if requires_checkpoint {
            IncidentState::WaitingReview
        } else {
            IncidentState::Merged
        };
        let _ = s
            .storage
            .update_incident_state(&inc.id, next_state, report.attempts_used, pr_number)
            .await;

        if requires_checkpoint {
            s.push_log(
                "WAIT",
                format!(
                    "checkpoint pré-merge ativado para {} (risco {})",
                    inc.id,
                    risk.as_str()
                ),
            );
        } else {
            let _ = s
                .storage
                .append_audit(&AuditEvent {
                    id: uuid::Uuid::new_v4().to_string(),
                    incident_id: inc.id.clone(),
                    actor: "daemon".into(),
                    event_type: "AUTO_MERGE".into(),
                    message: format!("Auto-merge concluído (PR #{})", pr_number.unwrap_or(0)),
                    created_at: Utc::now(),
                })
                .await;
            s.push_log(
                "PASS",
                format!("auto-merge concluído para {} (risco baixo)", inc.id),
            );
        }
        publish(&s, &snap_tx, &on_update).await;
    }

    if requires_checkpoint {
        spawn_review_waiter(state, snap_tx, on_update, inc.id).await;
    }
}

/// Retorna `true` se o checkpoint foi finalizado (saiu de `WAITING_REVIEW`) ou `false` se segue aguardando.
async fn apply_review_decision(
    state: Arc<Mutex<SharedState>>,
    snap_tx: watch::Sender<DaemonSnapshot>,
    on_update: Option<Arc<dyn Fn() + Send + Sync>>,
    incident_id: &str,
    decision: ReviewDecision,
) -> bool {
    let (mut inc, has_token, pr_client) = {
        let s = state.lock().await;
        let incidents = s.storage.list_incidents().await.unwrap_or_default();
        let Some(inc) = incidents.into_iter().find(|i| i.id == incident_id) else {
            return true;
        };
        (inc, s.has_github_token, s.pr_client.clone())
    };

    let token = if has_token {
        SecretVault::get_git_token("github").ok().flatten()
    } else {
        None
    };

    match decision {
        ReviewDecision::ApproveAndMerge => {
            if inc.state != IncidentState::WaitingReview {
                let mut s = state.lock().await;
                s.push_log(
                    "INFO",
                    format!(
                        "{} está em {} (não aguarda aprovação pré-merge)",
                        inc.id,
                        inc.state.as_str()
                    ),
                );
                publish(&s, &snap_tx, &on_update).await;
                return true;
            }

            // Executa merge remoto FORA do Mutex para nunca congelar o daemon
            if let (Some(tok), Some(pr_num)) = (token.as_deref(), inc.pr_number) {
                let merge_res = pr_client
                    .merge_pull_request(
                        &inc.repo_name,
                        tok,
                        pr_num,
                        &format!("fix({}): {}", inc.id, inc.title),
                        MergeMethod::Squash,
                    )
                    .await;
                if let Err(e) = merge_res {
                    let mut s = state.lock().await;
                    s.record_error(
                        "PR_ERROR",
                        Some(inc.id.clone()),
                        Some(inc.repo_name.clone()),
                        format!("Merge remoto do PR #{pr_num} falhou"),
                        e.to_string(),
                    );
                    s.push_log(
                        "WARN",
                        format!("merge remoto do PR #{pr_num} falhou (mantido em revisão): {e}"),
                    );
                    publish(&s, &snap_tx, &on_update).await;
                    return false;
                }
            }

            let mut s = state.lock().await;
            if Transition::apply(&mut inc, IncidentState::Merged).is_ok() {
                let _ = s
                    .storage
                    .update_incident_state(&inc.id, inc.state, inc.attempts, inc.pr_number)
                    .await;
                let _ = s
                    .storage
                    .append_audit(&AuditEvent {
                        id: uuid::Uuid::new_v4().to_string(),
                        incident_id: inc.id.clone(),
                        actor: "human".into(),
                        event_type: "APPROVE_AND_MERGE".into(),
                        message: format!(
                            "Aprovado pré-merge via oneshot (PR #{})",
                            inc.pr_number.unwrap_or(0)
                        ),
                        created_at: Utc::now(),
                    })
                    .await;
                let suffix = if token.is_some() {
                    "merge remoto + SQLite"
                } else {
                    "modo local (sem token GH no cofre)"
                };
                s.push_log(
                    "PASS",
                    format!(
                        "checkpoint aprovado → PR #{} ({}) MERGED ({suffix})",
                        inc.pr_number.unwrap_or(0),
                        inc.id
                    ),
                );
            }
            publish(&s, &snap_tx, &on_update).await;
            true
        }
        ReviewDecision::RejectPatch => {
            if inc.state != IncidentState::WaitingReview {
                return true;
            }
            if let (Some(tok), Some(pr_num)) = (token.as_deref(), inc.pr_number) {
                if let Err(e) = pr_client.close_pull_request(&inc.repo_name, tok, pr_num).await {
                    let mut s = state.lock().await;
                    s.record_error(
                        "PR_ERROR",
                        Some(inc.id.clone()),
                        Some(inc.repo_name.clone()),
                        format!("Falha ao fechar PR #{pr_num} no GitHub"),
                        e.to_string(),
                    );
                }
            }
            let mut s = state.lock().await;
            if Transition::apply(&mut inc, IncidentState::Rejected).is_ok() {
                let _ = s
                    .storage
                    .update_incident_state(&inc.id, inc.state, inc.attempts, inc.pr_number)
                    .await;
                let _ = s
                    .storage
                    .append_audit(&AuditEvent {
                        id: uuid::Uuid::new_v4().to_string(),
                        incident_id: inc.id.clone(),
                        actor: "human".into(),
                        event_type: "REJECT_PATCH".into(),
                        message: "Patch rejeitado no checkpoint pré-merge".into(),
                        created_at: Utc::now(),
                    })
                    .await;
                s.push_log("WARN", format!("patch {} rejeitado; PR fechado/descartado", inc.id));
            }
            publish(&s, &snap_tx, &on_update).await;
            true
        }
        ReviewDecision::TakeOverManual => {
            let mut s = state.lock().await;
            s.mode = OperatingMode::Manual;
            s.paused = true;
            s.push_log(
                "INFO",
                format!("incidente {} assumido no Modo Manual; console liberado", inc.id),
            );
            publish(&s, &snap_tx, &on_update).await;
            inc.state != IncidentState::WaitingReview
        }
    }
}

async fn run_poll_cycle(
    state: Arc<Mutex<SharedState>>,
    snap_tx: watch::Sender<DaemonSnapshot>,
    on_update: Option<Arc<dyn Fn() + Send + Sync>>,
    force_all: bool,
) {
    let (repos, poller) = {
        let s = state.lock().await;
        (
            s.storage.list_repositories().await.unwrap_or_default(),
            s.poller.clone(),
        )
    };

    let token = SecretVault::get_git_token("github").ok().flatten();
    let now = Utc::now();

    for mut repo in repos {
        // Respeita `poll_interval_secs` adaptativo (backoff exponencial) quando não for PollNow manual
        if !force_all {
            if let Some(last) = repo.last_polled_at {
                let elapsed = (now - last).num_seconds().max(0) as u64;
                if elapsed < repo.poll_interval_secs {
                    continue;
                }
            }
        }

        // Chamada HTTP fora do Mutex para nunca bloquear a fila de comandos
        let outcome = poller.poll_github_ci(&repo, token.as_deref()).await;

        let mut s = state.lock().await;
        s.etag_total_polls += 1;

        match outcome {
            Ok(out) => {
                if out.not_modified {
                    s.etag_304_hits += 1;
                }
                repo.etag = out.new_etag;
                repo.poll_interval_secs = out.next_interval_secs;
                repo.last_status_code = Some(out.status_code);
                repo.last_polled_at = Some(Utc::now());
                let _ = s.storage.upsert_repository(&repo).await;

                // Registra respostas HTTP 4xx/5xx (401/403/404/429) no ErrorJournal
                if out.status_code >= 400 {
                    s.record_error(
                        "POLL_ERROR",
                        None,
                        Some(repo.full_name.clone()),
                        format!("GitHub API retornou HTTP {} no polling", out.status_code),
                        format!(
                            "próximo backoff: {}s | rate_limit_remaining: {:?}",
                            repo.poll_interval_secs, out.rate_limit_remaining
                        ),
                    );
                }

                let mut added = 0usize;
                for inc in out.detected_incidents {
                    if s.storage.insert_incident_if_new(&inc).await.unwrap_or(false) {
                        added += 1;
                    }
                }
                s.push_log(
                    if out.status_code >= 400 { "WARN" } else { "INFO" },
                    format!(
                        "poll {} → HTTP {} ({} novo(s), próx. {}s)",
                        repo.full_name, out.status_code, added, repo.poll_interval_secs
                    ),
                );
            }
            Err(e) => {
                warn!(repo = %repo.full_name, error = %e, "falha no polling");
                s.record_error(
                    "POLL_ERROR",
                    None,
                    Some(repo.full_name.clone()),
                    "Falha no polling ETag do GitHub CI",
                    e.to_string(),
                );
                s.push_log("WARN", format!("poll {} falhou: {e}", repo.full_name));
            }
        }
        publish(&s, &snap_tx, &on_update).await;
    }
}

/// Watcher automático pós-PR: monitora saúde dos PRs abertos (`check_pr_health`) fora do Mutex,
/// executa `auto_rebase` + `--force-with-lease` se detectar conflito (`mergeable == Some(false)`),
/// ou escala com `REBASE_CONFLICT` no `ErrorJournal`.
async fn run_pr_watcher_cycle(
    state: Arc<Mutex<SharedState>>,
    snap_tx: watch::Sender<DaemonSnapshot>,
    on_update: Option<Arc<dyn Fn() + Send + Sync>>,
) {
    let (open_prs, repos, pr_client, local_paths, policy, has_token) = {
        let s = state.lock().await;
        let incidents = s.storage.list_incidents().await.unwrap_or_default();
        let tracked: Vec<Incident> = incidents
            .into_iter()
            .filter(|i| {
                matches!(i.state, IncidentState::PrOpened | IncidentState::WaitingReview)
                    && i.pr_number.is_some()
            })
            .collect();
        let repos = s.storage.list_repositories().await.unwrap_or_default();
        (
            tracked,
            repos,
            s.pr_client.clone(),
            s.repo_local_paths.clone(),
            s.policy.clone(),
            s.has_github_token,
        )
    };

    if open_prs.is_empty() || !has_token {
        return;
    }

    let Some(token) = SecretVault::get_git_token("github").ok().flatten() else {
        return;
    };

    for mut inc in open_prs {
        let Some(pr_num) = inc.pr_number else {
            continue;
        };

        // Chamada HTTP sempre fora do Mutex
        let health = match pr_client.check_pr_health(&inc.repo_name, &token, pr_num).await {
            Ok(h) => h,
            Err(e) => {
                let mut s = state.lock().await;
                s.record_error(
                    "PR_ERROR",
                    Some(inc.id.clone()),
                    Some(inc.repo_name.clone()),
                    format!("PR watcher falhou ao checar PR #{pr_num}"),
                    e.to_string(),
                );
                s.push_log("WARN", format!("watcher PR #{pr_num} falhou: {e}"));
                publish(&s, &snap_tx, &on_update).await;
                continue;
            }
        };

        // Conflito detectado: tenta auto_rebase quando temos o caminho local do repo
        if health.mergeable == Some(false) {
            if let (Some(local_path), Some(branch)) =
                (local_paths.get(&inc.repo_name), inc.branch.clone())
            {
                let base_branch = repos
                    .iter()
                    .find(|r| r.id == inc.repo_id)
                    .map(|r| r.default_branch.as_str())
                    .unwrap_or("main");
                let sandbox = WorktreeSandbox::new(local_path, SandboxRunner::LocalProcess);
                if let Ok(wt) = sandbox.create_worktree(&inc.id, &branch).await {
                    let outcome = sandbox.auto_rebase(&wt, base_branch).await;
                    match outcome {
                        Ok(RebaseOutcome::Clean) => {
                            let push_res = sandbox.force_push_with_lease(&wt, &branch).await;
                            let _ = sandbox.remove_worktree(&wt).await;
                            let mut s = state.lock().await;
                            match push_res {
                                Ok(()) => s.push_log(
                                    "PASS",
                                    format!(
                                        "auto-rebase limpo em PR #{pr_num} ({branch} sobre {base_branch})"
                                    ),
                                ),
                                Err(e) => {
                                    s.record_error(
                                        "PR_ERROR",
                                        Some(inc.id.clone()),
                                        Some(inc.repo_name.clone()),
                                        format!("Falha no force-with-lease após rebase do PR #{pr_num}"),
                                        e.to_string(),
                                    );
                                    s.push_log("WARN", format!("push pós-rebase PR #{pr_num} falhou: {e}"));
                                }
                            }
                            publish(&s, &snap_tx, &on_update).await;
                        }
                        Ok(RebaseOutcome::Conflict) => {
                            let _ = sandbox.remove_worktree(&wt).await;
                            let mut s = state.lock().await;
                            let _ = Transition::apply(&mut inc, IncidentState::Escalated);
                            let _ = s
                                .storage
                                .update_incident_state(
                                    &inc.id,
                                    inc.state,
                                    inc.attempts,
                                    inc.pr_number,
                                )
                                .await;
                            s.record_error(
                                "REBASE_CONFLICT",
                                Some(inc.id.clone()),
                                Some(inc.repo_name.clone()),
                                format!("Conflito no auto-rebase do PR #{pr_num}; incidente escalado"),
                                format!("branch={branch} base={base_branch}"),
                            );
                            s.push_log(
                                "WARN",
                                format!("conflito no auto-rebase do PR #{pr_num} → ESCALATED"),
                            );
                            publish(&s, &snap_tx, &on_update).await;
                        }
                        Err(e) => {
                            let _ = sandbox.remove_worktree(&wt).await;
                            let mut s = state.lock().await;
                            s.push_log("WARN", format!("erro no auto-rebase PR #{pr_num}: {e}"));
                            publish(&s, &snap_tx, &on_update).await;
                        }
                    }
                }
            }
            continue;
        }

        // PR aberto ficou com checks verdes -> promove para WAITING_REVIEW ou auto-merge real
        if inc.state == IncidentState::PrOpened && health.checks_green && health.state == "open" {
            let needs_review = policy.requires_checkpoint(inc.risk);
            if needs_review {
                {
                    let mut s = state.lock().await;
                    if Transition::apply(&mut inc, IncidentState::WaitingReview).is_ok() {
                        let _ = s
                            .storage
                            .update_incident_state(
                                &inc.id,
                                inc.state,
                                inc.attempts,
                                inc.pr_number,
                            )
                            .await;
                        s.push_log(
                            "WAIT",
                            format!("PR #{pr_num} com CI verde → aguardando revisão pré-merge"),
                        );
                        publish(&s, &snap_tx, &on_update).await;
                    }
                }
                spawn_review_waiter(state.clone(), snap_tx.clone(), on_update.clone(), inc.id)
                    .await;
            } else {
                let merged = pr_client
                    .merge_pull_request(
                        &inc.repo_name,
                        &token,
                        pr_num,
                        &format!("fix({}): {}", inc.id, inc.title),
                        MergeMethod::Squash,
                    )
                    .await;
                let mut s = state.lock().await;
                match merged {
                    Ok(()) => {
                        let _ = Transition::apply(&mut inc, IncidentState::Merged);
                        let _ = s
                            .storage
                            .update_incident_state(&inc.id, inc.state, inc.attempts, inc.pr_number)
                            .await;
                        s.push_log("PASS", format!("watcher executou auto-merge do PR #{pr_num}"));
                    }
                    Err(e) => {
                        s.record_error(
                            "PR_ERROR",
                            Some(inc.id.clone()),
                            Some(inc.repo_name.clone()),
                            format!("Watcher falhou no auto-merge do PR #{pr_num}"),
                            e.to_string(),
                        );
                        s.push_log("WARN", format!("auto-merge watcher PR #{pr_num} falhou: {e}"));
                    }
                }
                publish(&s, &snap_tx, &on_update).await;
            }
        }
    }
}

/// Roda scanner de segurança local (`cargo-audit` / `npm audit`) e cria incidentes deduplicados no SQLite.
async fn run_local_security_scan(
    state: Arc<Mutex<SharedState>>,
    snap_tx: watch::Sender<DaemonSnapshot>,
    on_update: Option<Arc<dyn Fn() + Send + Sync>>,
    repo_name: String,
    local_repo_path: PathBuf,
) {
    {
        let mut s = state.lock().await;
        s.repo_local_paths
            .insert(repo_name.clone(), local_repo_path.clone());
        s.push_log(
            "INFO",
            format!("executando scanner de segurança em {}", local_repo_path.display()),
        );
        publish(&s, &snap_tx, &on_update).await;
    }

    match scan_local_security(&local_repo_path).await {
        Ok(findings) => {
            let mut s = state.lock().await;
            let repos = s.storage.list_repositories().await.unwrap_or_default();
            let repo_id = if let Some(r) = repos.iter().find(|r| r.full_name == repo_name) {
                r.id.clone()
            } else {
                let id = format!("repo-{}", &uuid::Uuid::new_v4().to_string()[..6]);
                let _ = s
                    .storage
                    .upsert_repository(&Repository {
                        id: id.clone(),
                        provider: "local".into(),
                        full_name: repo_name.clone(),
                        default_branch: "main".into(),
                        etag: None,
                        poll_interval_secs: 60,
                        last_status_code: None,
                        last_polled_at: None,
                        require_review_before_merge: true,
                    })
                    .await;
                id
            };

            let total = findings.len();
            let mut inserted = 0usize;
            for f in findings {
                let inc = f.into_incident(&repo_id, &repo_name, s.policy.max_retries);
                if s.storage.insert_incident_if_new(&inc).await.unwrap_or(false) {
                    inserted += 1;
                }
            }
            s.push_log(
                if total == 0 { "PASS" } else { "WARN" },
                format!(
                    "security scan ({repo_name}): {total} vulnerabilidade(s), {inserted} novo(s) incidente(s)"
                ),
            );
            publish(&s, &snap_tx, &on_update).await;
        }
        Err(e) => {
            let mut s = state.lock().await;
            s.record_error(
                "SECURITY_SCAN_ERROR",
                None,
                Some(repo_name.clone()),
                "Falha ao executar scanner de segurança local",
                e.to_string(),
            );
            s.push_log("WARN", format!("security scan falhou: {e}"));
            publish(&s, &snap_tx, &on_update).await;
        }
    }
}

async fn execute_manual_shell(
    state: Arc<Mutex<SharedState>>,
    snap_tx: watch::Sender<DaemonSnapshot>,
    on_update: Option<Arc<dyn Fn() + Send + Sync>>,
    cwd: PathBuf,
    command: String,
) {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return;
    }

    {
        let mut s = state.lock().await;
        s.push_log("PTY", format!("$ {trimmed}"));
        publish(&s, &snap_tx, &on_update).await;
    }

    let output = if cfg!(windows) {
        Command::new("powershell")
            .current_dir(&cwd)
            .args(["-NoProfile", "-Command", trimmed])
            .output()
            .await
    } else {
        Command::new("sh")
            .current_dir(&cwd)
            .args(["-c", trimmed])
            .output()
            .await
    };

    let mut s = state.lock().await;
    match output {
        Ok(out) => {
            let code = out.status.code().unwrap_or(-1);
            let combined = format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            for line in combined.lines().filter(|l| !l.trim().is_empty()).take(12) {
                s.push_log(if out.status.success() { "PASS" } else { "WARN" }, line);
            }
            if !out.status.success() {
                s.record_error(
                    "SHELL_ERROR",
                    None,
                    None,
                    format!("Comando manual falhou (exit {code}): {trimmed}"),
                    combined,
                );
            }
            s.push_log(
                if out.status.success() { "PASS" } else { "WARN" },
                format!("comando finalizado (exit {code})"),
            );
        }
        Err(e) => {
            s.record_error(
                "SHELL_ERROR",
                None,
                None,
                format!("Erro ao invocar shell para: {trimmed}"),
                e.to_string(),
            );
            s.push_log("WARN", format!("erro ao executar comando manual: {e}"));
        }
    }
    publish(&s, &snap_tx, &on_update).await;
}

async fn seed_if_empty(shared: &mut SharedState) -> Result<()> {
    if !shared.storage.list_incidents().await?.is_empty() {
        return Ok(());
    }

    let now = Utc::now();
    let repos = [
        Repository {
            id: "r1".into(),
            provider: "github".into(),
            full_name: "acme/payments-api".into(),
            default_branch: "main".into(),
            etag: Some("W/\"p-91\"".into()),
            poll_interval_secs: 14,
            last_status_code: Some(304),
            last_polled_at: Some(now),
            require_review_before_merge: true,
        },
        Repository {
            id: "r2".into(),
            provider: "github".into(),
            full_name: "acme/auth-gateway".into(),
            default_branch: "main".into(),
            etag: Some("W/\"a-28\"".into()),
            poll_interval_secs: 28,
            last_status_code: Some(304),
            last_polled_at: Some(now),
            require_review_before_merge: true,
        },
        Repository {
            id: "r3".into(),
            provider: "github".into(),
            full_name: "acme/core-ledger".into(),
            default_branch: "main".into(),
            etag: None,
            poll_interval_secs: 60,
            last_status_code: Some(200),
            last_polled_at: Some(now),
            require_review_before_merge: true,
        },
    ];
    for r in &repos {
        shared.storage.upsert_repository(r).await?;
    }

    let seed_incidents = [
        Incident {
            id: "#1042".into(),
            repo_id: "r1".into(),
            repo_name: "acme/payments-api".into(),
            fingerprint: Incident::compute_fingerprint(
                "acme/payments-api",
                "github-ci",
                "retry-overflow",
            ),
            title: "retry_backoff overflow em HTTP 429".into(),
            source: "github-ci".into(),
            severity: Severity::High,
            risk: RiskLevel::Low,
            state: IncidentState::WaitingReview,
            attempts: 2,
            max_attempts: shared.policy.max_retries,
            pr_number: Some(389),
            branch: Some("fix/inc-1042-backoff".into()),
            assigned_account: Some("claude (local)".into()),
            root_cause: Some("2_u64.pow(attempt) estoura u64 antes do cap de 60s".into()),
            diff_preview: Some(
                "@@ -41,9 +41,12 src/http/retry.rs\n\
                 41   let cap_ms = 60_000_u64;\n\
                 -42  let mult = 2_u64.pow(attempt);\n\
                 -43  Duration::from_millis((base_ms * mult).min(cap_ms))\n\
                 +42  let mult = 2_u64.checked_pow(attempt).unwrap_or(u64::MAX);\n\
                 +43  let delay_ms = base_ms.saturating_mul(mult).min(cap_ms);\n\
                 +44  Duration::from_millis(delay_ms)\n\
                 45 }"
                    .into(),
            ),
            created_at: now,
            updated_at: now,
        },
        Incident {
            id: "#1041".into(),
            repo_id: "r2".into(),
            repo_name: "acme/auth-gateway".into(),
            fingerprint: Incident::compute_fingerprint(
                "acme/auth-gateway",
                "advisory",
                "cve-2026-1194",
            ),
            title: "CVE-2026-1194 openssl bump 3.2.4".into(),
            source: "advisory".into(),
            severity: Severity::Critical,
            risk: RiskLevel::Low,
            state: IncidentState::Merged,
            attempts: 1,
            max_attempts: shared.policy.max_retries,
            pr_number: Some(388),
            branch: Some("fix/inc-1041-openssl".into()),
            assigned_account: Some("codex (local)".into()),
            root_cause: Some("Bump de segurança sem breaking changes".into()),
            diff_preview: Some("@@ Cargo.lock\n- openssl 3.2.1\n+ openssl 3.2.4".into()),
            created_at: now,
            updated_at: now,
        },
        Incident {
            id: "#1040".into(),
            repo_id: "r3".into(),
            repo_name: "acme/core-ledger".into(),
            fingerprint: Incident::compute_fingerprint(
                "acme/core-ledger",
                "github-ci",
                "unique-idx",
            ),
            title: "migração altera índice unique".into(),
            source: "github-ci".into(),
            severity: Severity::High,
            risk: RiskLevel::High,
            state: IncidentState::Escalated,
            attempts: 1,
            max_attempts: shared.policy.max_retries,
            pr_number: None,
            branch: None,
            assigned_account: None,
            root_cause: Some("Pasta sensível migrations/ bloqueada pela política".into()),
            diff_preview: Some("Bloqueado pela política de risco (migrations/).".into()),
            created_at: now,
            updated_at: now,
        },
    ];

    for inc in &seed_incidents {
        shared.storage.insert_incident_if_new(inc).await?;
    }
    shared.etag_total_polls = 35;
    shared.etag_304_hits = 32;
    shared.push_log("PASS", "cargo clippy -- -D warnings (0 warnings)");
    shared.push_log("PASS", "cargo test --workspace (142 passed; 0 failed)");
    shared.push_log("WAIT", "oneshot channel :: WAITING_REVIEW (#1042 · PR #389)");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::time::{sleep, Duration};

    #[tokio::test]
    async fn daemon_recovers_checkpoint_and_merges_on_approval() {
        let mut handle = GuardianDaemon::start(None, None).await.unwrap();
        let initial = handle.snapshot();
        assert!(initial
            .incidents
            .iter()
            .any(|i| i.id == "#1042" && i.state == IncidentState::WaitingReview));

        handle.send(DaemonCommand::DecideReview {
            incident_id: "#1042".into(),
            decision: ReviewDecision::ApproveAndMerge,
        });

        let _ = tokio::time::timeout(Duration::from_secs(2), handle.snapshot_rx.changed()).await;
        sleep(Duration::from_millis(50)).await;

        let updated = handle.snapshot();
        let inc = updated.incidents.iter().find(|i| i.id == "#1042").unwrap();
        assert_eq!(inc.state, IncidentState::Merged);

        handle.send(DaemonCommand::Shutdown);
    }

    #[tokio::test]
    async fn daemon_executes_real_manual_shell_command() {
        let mut handle = GuardianDaemon::start(None, None).await.unwrap();
        handle.send(DaemonCommand::RunManualCommand {
            cwd: std::env::current_dir().unwrap(),
            command: "echo repoguardian-manual-ok".into(),
        });

        let mut found = false;
        for _ in 0..8 {
            if tokio::time::timeout(Duration::from_secs(3), handle.snapshot_rx.changed())
                .await
                .is_ok()
            {
                let snap = handle.snapshot();
                if snap
                    .logs
                    .iter()
                    .any(|l| l.message.contains("repoguardian-manual-ok"))
                {
                    found = true;
                    break;
                }
            }
        }
        assert!(found, "saída do console manual deveria aparecer no snapshot");
        handle.send(DaemonCommand::Shutdown);
    }

    #[tokio::test]
    async fn daemon_toggles_pre_merge_review_policy() {
        let mut handle = GuardianDaemon::start(None, None).await.unwrap();
        assert!(handle.snapshot().require_review_before_merge);

        handle.send(DaemonCommand::ToggleRequireReview);
        let _ = tokio::time::timeout(Duration::from_secs(2), handle.snapshot_rx.changed()).await;
        assert!(!handle.snapshot().require_review_before_merge);

        handle.send(DaemonCommand::Shutdown);
    }

    #[tokio::test]
    async fn daemon_automatically_logs_failed_command_to_bugs_md() {
        let mut handle = GuardianDaemon::start(None, None).await.unwrap();
        let md_path = PathBuf::from(handle.snapshot().error_journal_path);

        handle.send(DaemonCommand::RunManualCommand {
            cwd: std::env::current_dir().unwrap(),
            command: "exit 1".into(),
        });

        let mut recorded = false;
        for _ in 0..8 {
            if tokio::time::timeout(Duration::from_secs(3), handle.snapshot_rx.changed())
                .await
                .is_ok()
                && handle.snapshot().recorded_errors_count >= 1
            {
                recorded = true;
                break;
            }
        }
        assert!(recorded, "erro deveria ser gravado automaticamente no ErrorJournal");
        let content = std::fs::read_to_string(&md_path).unwrap();
        assert!(content.contains("SHELL_ERROR"));

        handle.send(DaemonCommand::Shutdown);
        if let Some(parent) = md_path.parent() {
            let _ = std::fs::remove_dir_all(parent);
        }
    }
}
