use anyhow::{bail, Result};
use async_trait::async_trait;
use guardian_core::ByosAccount;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::process::Command;
use tokio::sync::Mutex;
use tracing::{info, warn};

#[derive(Debug, Clone)]
pub struct AgentTaskRequest {
    pub incident_id: String,
    pub worktree_dir: PathBuf,
    pub prompt: String,
}

#[derive(Debug, Clone)]
pub struct AgentTaskOutput {
    pub provider_id: String,
    pub stdout: String,
    pub stderr: String,
    pub exit_code: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthStatus {
    Authenticated { session_path: String },
    MissingBinary,
    NotLoggedIn,
}

#[async_trait]
pub trait AgentProvider: Send + Sync {
    fn id(&self) -> &str;
    fn cli_binary(&self) -> &str;
    async fn check_auth(&self) -> AuthStatus;
    async fn run_task(&self, req: AgentTaskRequest) -> Result<AgentTaskOutput>;
}

/// Provedor BYOS (Bring Your Own Subscription — estilo Orca Dev).
/// Invoca diretamente o CLI oficial já autenticado na máquina, com lock serial por conta
/// para evitar conflitos de rotação de refresh token OAuth em tarefas paralelas.
pub struct CliSubscriptionProvider {
    id: String,
    binary: String,
    session_dir: PathBuf,
    base_args: Vec<String>,
    account_lock: Arc<Mutex<()>>,
}

impl CliSubscriptionProvider {
    pub fn new(
        id: impl Into<String>,
        binary: impl Into<String>,
        session_dir: PathBuf,
        base_args: Vec<String>,
    ) -> Self {
        Self {
            id: id.into(),
            binary: binary.into(),
            session_dir,
            base_args,
            account_lock: Arc::new(Mutex::new(())),
        }
    }

    fn binary_exists(&self) -> bool {
        binary_in_path(&self.binary)
    }
}

#[async_trait]
impl AgentProvider for CliSubscriptionProvider {
    fn id(&self) -> &str {
        &self.id
    }

    fn cli_binary(&self) -> &str {
        &self.binary
    }

    async fn check_auth(&self) -> AuthStatus {
        if !self.binary_exists() {
            return AuthStatus::MissingBinary;
        }
        if self.session_dir.exists() {
            AuthStatus::Authenticated {
                session_path: self.session_dir.to_string_lossy().into_owned(),
            }
        } else {
            AuthStatus::NotLoggedIn
        }
    }

    async fn run_task(&self, req: AgentTaskRequest) -> Result<AgentTaskOutput> {
        // Garante execução serial por conta OAuth (evita race de refresh token).
        let _guard = self.account_lock.lock().await;
        info!(provider = %self.id, incident = %req.incident_id, "executando CLI BYOS");

        let mut cmd = Command::new(&self.binary);
        cmd.current_dir(&req.worktree_dir)
            .args(&self.base_args)
            .arg(&req.prompt);

        let output = cmd.output().await?;
        Ok(AgentTaskOutput {
            provider_id: self.id.clone(),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
            exit_code: output.status.code().unwrap_or(-1),
        })
    }
}

/// Provedor local 100% offline via Ollama HTTP API (fallback quando nenhuma assinatura CLI estiver disponível).
pub struct OllamaFallbackProvider {
    id: String,
    endpoint: String,
    model: String,
    client: Client,
}

impl OllamaFallbackProvider {
    pub fn new(model: impl Into<String>) -> Self {
        let client = Client::builder()
            .timeout(Duration::from_secs(120))
            .build()
            .unwrap_or_default();
        Self {
            id: "ollama-local".into(),
            endpoint: "http://127.0.0.1:11434".into(),
            model: model.into(),
            client,
        }
    }
}

#[derive(Serialize)]
struct OllamaGenerateReq<'a> {
    model: &'a str,
    prompt: &'a str,
    stream: bool,
}

#[derive(Deserialize)]
struct OllamaGenerateResp {
    response: String,
}

#[async_trait]
impl AgentProvider for OllamaFallbackProvider {
    fn id(&self) -> &str {
        &self.id
    }

    fn cli_binary(&self) -> &str {
        "ollama"
    }

    async fn check_auth(&self) -> AuthStatus {
        let url = format!("{}/api/tags", self.endpoint);
        match self.client.get(&url).timeout(Duration::from_secs(2)).send().await {
            Ok(resp) if resp.status().is_success() => AuthStatus::Authenticated {
                session_path: format!("{} ({})", self.endpoint, self.model),
            },
            _ => AuthStatus::NotLoggedIn,
        }
    }

    async fn run_task(&self, req: AgentTaskRequest) -> Result<AgentTaskOutput> {
        let url = format!("{}/api/generate", self.endpoint);
        let body = OllamaGenerateReq {
            model: &self.model,
            prompt: &req.prompt,
            stream: false,
        };
        let resp = self.client.post(&url).json(&body).send().await?;
        let ok = resp.status().is_success();
        if !ok {
            let status = resp.status();
            return Ok(AgentTaskOutput {
                provider_id: self.id.clone(),
                stdout: String::new(),
                stderr: format!("ollama retornou HTTP {status}"),
                exit_code: 1,
            });
        }
        let parsed: OllamaGenerateResp = resp.json().await?;
        Ok(AgentTaskOutput {
            provider_id: self.id.clone(),
            stdout: parsed.response,
            stderr: String::new(),
            exit_code: 0,
        })
    }
}

/// Orquestra provedores BYOS em ordem de prioridade com hot-swap / fallback automático.
pub struct ProviderOrchestrator {
    ordered_ids: Vec<String>,
    providers: HashMap<String, Arc<dyn AgentProvider>>,
}

impl ProviderOrchestrator {
    pub fn new() -> Self {
        Self {
            ordered_ids: Vec::new(),
            providers: HashMap::new(),
        }
    }

    /// Monta o conjunto padrão de CLIs BYOS locais + fallback Ollama.
    pub fn with_default_local_providers() -> Self {
        let home = user_home_dir();
        let mut orch = Self::new();

        orch.register(Arc::new(CliSubscriptionProvider::new(
            "claude-default",
            "claude",
            home.join(".claude"),
            vec!["-p".into()],
        )));
        orch.register(Arc::new(CliSubscriptionProvider::new(
            "codex-default",
            "codex",
            home.join(".codex"),
            vec!["exec".into()],
        )));
        orch.register(Arc::new(CliSubscriptionProvider::new(
            "gemini-default",
            "gemini",
            home.join(".gemini"),
            vec!["-p".into()],
        )));
        orch.register(Arc::new(OllamaFallbackProvider::new("qwen2.5-coder:14b")));
        orch
    }

    pub fn register(&mut self, provider: Arc<dyn AgentProvider>) {
        let id = provider.id().to_owned();
        if !self.providers.contains_key(&id) {
            self.ordered_ids.push(id.clone());
        }
        self.providers.insert(id, provider);
    }

    /// Executa a tarefa no primeiro provedor autenticado; em caso de falha ou cota esgotada,
    /// faz fallback automático para o próximo provedor disponível.
    pub async fn run_with_fallback(&self, req: AgentTaskRequest) -> Result<AgentTaskOutput> {
        let mut errors = Vec::new();
        for id in &self.ordered_ids {
            let Some(provider) = self.providers.get(id) else {
                continue;
            };
            if !matches!(provider.check_auth().await, AuthStatus::Authenticated { .. }) {
                continue;
            }
            match provider.run_task(req.clone()).await {
                Ok(out) if out.exit_code == 0 => return Ok(out),
                Ok(out) => {
                    warn!(provider = %id, exit = out.exit_code, "provedor falhou, tentando fallback");
                    errors.push(format!("{id}: exit {} ({})", out.exit_code, out.stderr.trim()));
                }
                Err(e) => {
                    warn!(provider = %id, error = %e, "erro no provedor, tentando fallback");
                    errors.push(format!("{id}: {e}"));
                }
            }
        }
        bail!(
            "nenhum provedor BYOS/Ollama disponível concluiu a tarefa ({})",
            if errors.is_empty() {
                "nenhuma sessão autenticada encontrada".into()
            } else {
                errors.join(" | ")
            }
        )
    }
}

impl Default for ProviderOrchestrator {
    fn default() -> Self {
        Self::new()
    }
}

fn user_home_dir() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn binary_in_path(bin: &str) -> bool {
    let probe = if cfg!(windows) { "where" } else { "which" };
    std::process::Command::new(probe)
        .arg(bin)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Detecta automaticamente CLIs BYOS instalados e pastas de sessão locais (estilo Orca Dev).
pub fn discover_local_byos_accounts() -> Vec<ByosAccount> {
    let home = user_home_dir();

    let candidates = [
        ("claude-default", "claude", "claude (local)", ".claude"),
        ("codex-default", "codex", "codex (local)", ".codex"),
        ("gemini-default", "gemini", "gemini-cli", ".gemini"),
        ("ollama-local", "ollama", "ollama (fallback)", ".ollama"),
    ];

    candidates
        .into_iter()
        .map(|(id, bin, label, dotdir)| {
            let session = home.join(dotdir);
            let exists = Path::new(&session).exists();
            let bin_ok = binary_in_path(bin);
            ByosAccount {
                id: id.into(),
                cli_name: bin.into(),
                label: label.into(),
                session_path: format!("~/{dotdir}"),
                authenticated: exists && bin_ok,
                quota_pct: 0,
                locked_by_incident: None,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeProvider {
        id: &'static str,
        auth: bool,
        succeeds: bool,
    }

    #[async_trait]
    impl AgentProvider for FakeProvider {
        fn id(&self) -> &str {
            self.id
        }
        fn cli_binary(&self) -> &str {
            self.id
        }
        async fn check_auth(&self) -> AuthStatus {
            if self.auth {
                AuthStatus::Authenticated {
                    session_path: "test".into(),
                }
            } else {
                AuthStatus::NotLoggedIn
            }
        }
        async fn run_task(&self, _req: AgentTaskRequest) -> Result<AgentTaskOutput> {
            Ok(AgentTaskOutput {
                provider_id: self.id.into(),
                stdout: format!("ok from {}", self.id),
                stderr: if self.succeeds { "" } else { "quota exceeded" }.into(),
                exit_code: if self.succeeds { 0 } else { 1 },
            })
        }
    }

    #[tokio::test]
    async fn falls_back_to_next_authenticated_provider() {
        let mut orch = ProviderOrchestrator::new();
        orch.register(Arc::new(FakeProvider { id: "claude", auth: true, succeeds: false }));
        orch.register(Arc::new(FakeProvider { id: "codex", auth: false, succeeds: true }));
        orch.register(Arc::new(FakeProvider { id: "ollama", auth: true, succeeds: true }));

        let out = orch
            .run_with_fallback(AgentTaskRequest {
                incident_id: "INC-1".into(),
                worktree_dir: PathBuf::from("."),
                prompt: "fix overflow".into(),
            })
            .await
            .unwrap();

        assert_eq!(out.provider_id, "ollama");
        assert_eq!(out.exit_code, 0);
    }
}
