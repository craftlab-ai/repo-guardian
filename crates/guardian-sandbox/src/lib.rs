pub mod security;

pub use security::{
    parse_cargo_audit_json, parse_npm_audit_json, scan_local_security, SecurityFinding,
};

use anyhow::{bail, Context, Result};
use guardian_agents::{AgentTaskRequest, ProviderOrchestrator};
use guardian_core::PatchSummary;
use std::path::{Path, PathBuf};
use std::time::Instant;
use tokio::process::Command;
use tracing::{info, warn};

#[derive(Debug, Clone)]
pub enum SandboxRunner {
    /// Executa diretamente no processo local dentro do `git worktree` isolado.
    LocalProcess,
    /// Executa em container Docker sem rede (`--network=none`) montando apenas o worktree.
    DockerContainer { image: String },
}

#[derive(Debug, Clone)]
pub struct ValidationResult {
    pub passed: bool,
    pub exit_code: i32,
    pub log_lines: Vec<String>,
    pub diff_text: String,
    pub summary: PatchSummary,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RebaseOutcome {
    Clean,
    Conflict,
}

#[derive(Debug, Clone)]
pub struct RemediationReport {
    pub attempts_used: u32,
    pub succeeded: bool,
    pub provider_used: Option<String>,
    pub validation: ValidationResult,
}

/// Gerencia `git worktree` isolados + validação determinística (Local ou Docker) + loop de autocorreção.
pub struct WorktreeSandbox {
    repo_root: PathBuf,
    worktrees_base: PathBuf,
    runner: SandboxRunner,
}

impl WorktreeSandbox {
    pub fn new(repo_root: impl Into<PathBuf>, runner: SandboxRunner) -> Self {
        let repo_root = repo_root.into();
        let worktrees_base = repo_root.join(".rg").join("worktrees");
        Self {
            repo_root,
            worktrees_base,
            runner,
        }
    }

    pub async fn create_worktree(&self, incident_id: &str, branch: &str) -> Result<PathBuf> {
        tokio::fs::create_dir_all(&self.worktrees_base).await?;
        let safe_id = sanitize_identifier(incident_id);
        let target = self.worktrees_base.join(safe_id);

        // Limpa qualquer worktree órfão anterior para permitir nova tentativa limpa
        if target.exists() {
            let _ = self.remove_worktree(&target).await;
            let _ = tokio::fs::remove_dir_all(&target).await;
        }
        let _ = Command::new("git")
            .current_dir(&self.repo_root)
            .args(["worktree", "prune"])
            .output()
            .await;

        let out = Command::new("git")
            .current_dir(&self.repo_root)
            .args(["worktree", "add", "-B", branch])
            .arg(&target)
            .output()
            .await
            .context("falha ao invocar git worktree add")?;

        if !out.status.success() {
            bail!(
                "git worktree add falhou: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }

        info!(worktree = %target.display(), branch = %branch, "worktree isolado criado");
        Ok(target)
    }

    pub async fn remove_worktree(&self, target: &Path) -> Result<()> {
        let _ = Command::new("git")
            .current_dir(&self.repo_root)
            .args(["worktree", "remove", "--force"])
            .arg(target)
            .output()
            .await;
        Ok(())
    }

    /// Faz stage, commit semântico e push da branch isolada para `origin`.
    pub async fn commit_and_push(
        &self,
        worktree: &Path,
        branch: &str,
        commit_message: &str,
    ) -> Result<()> {
        let add = Command::new("git")
            .current_dir(worktree)
            .args(["add", "-A"])
            .output()
            .await?;
        if !add.status.success() {
            bail!("git add falhou: {}", String::from_utf8_lossy(&add.stderr));
        }

        let commit = Command::new("git")
            .current_dir(worktree)
            .args(["commit", "-m", commit_message])
            .output()
            .await?;
        if !commit.status.success() {
            bail!(
                "git commit falhou: {}",
                String::from_utf8_lossy(&commit.stderr)
            );
        }

        let push = Command::new("git")
            .current_dir(worktree)
            .args(["push", "-u", "origin", branch])
            .output()
            .await?;
        if !push.status.success() {
            bail!("git push falhou: {}", String::from_utf8_lossy(&push.stderr));
        }
        info!(branch = %branch, "patch comitado e enviado para origin");
        Ok(())
    }

    /// Tenta auto-rebase sobre `origin/<base_branch>`; em conflito, aborta com segurança para escalar.
    pub async fn auto_rebase(&self, worktree: &Path, base_branch: &str) -> Result<RebaseOutcome> {
        let fetch = Command::new("git")
            .current_dir(worktree)
            .args(["fetch", "origin", base_branch])
            .output()
            .await?;
        if !fetch.status.success() {
            bail!("git fetch falhou: {}", String::from_utf8_lossy(&fetch.stderr));
        }

        let target = format!("origin/{base_branch}");
        let rebase = Command::new("git")
            .current_dir(worktree)
            .args(["rebase", &target])
            .output()
            .await?;

        if rebase.status.success() {
            Ok(RebaseOutcome::Clean)
        } else {
            let _ = Command::new("git")
                .current_dir(worktree)
                .args(["rebase", "--abort"])
                .output()
                .await;
            warn!(base = %base_branch, "conflito detectado no auto-rebase; abortado com segurança");
            Ok(RebaseOutcome::Conflict)
        }
    }

    /// Atualiza branch remota após auto-rebase limpo usando `--force-with-lease` (nunca `--force` cego).
    pub async fn force_push_with_lease(&self, worktree: &Path, branch: &str) -> Result<()> {
        let push = Command::new("git")
            .current_dir(worktree)
            .args(["push", "--force-with-lease", "origin", branch])
            .output()
            .await?;
        if !push.status.success() {
            bail!(
                "git push --force-with-lease falhou: {}",
                String::from_utf8_lossy(&push.stderr)
            );
        }
        Ok(())
    }

    /// Coleta `git diff` e `git diff --numstat` reais do worktree — incluindo arquivos novos
    /// não rastreados (`git add -N .`) para impedir bypass na avaliação de risco (`RiskPolicy`).
    pub async fn inspect_diff(&self, worktree: &Path) -> Result<(String, Vec<String>, usize, usize)> {
        // Intent-to-add marca arquivos novos para aparecerem no diff sem fazer commit nem perder status
        let _ = Command::new("git")
            .current_dir(worktree)
            .args(["add", "-N", "."])
            .output()
            .await;

        let diff_out = Command::new("git")
            .current_dir(worktree)
            .args(["diff"])
            .output()
            .await?;
        let diff_text = String::from_utf8_lossy(&diff_out.stdout).into_owned();

        let stat_out = Command::new("git")
            .current_dir(worktree)
            .args(["diff", "--numstat"])
            .output()
            .await?;
        let (mut files, added, removed) =
            parse_git_numstat(&String::from_utf8_lossy(&stat_out.stdout));

        // Garante que qualquer arquivo em `git status --porcelain` também esteja listado
        let status_out = Command::new("git")
            .current_dir(worktree)
            .args(["status", "--porcelain"])
            .output()
            .await?;
        for path in parse_git_porcelain_paths(&String::from_utf8_lossy(&status_out.stdout)) {
            if !files.contains(&path) {
                files.push(path);
            }
        }

        Ok((diff_text, files, added, removed))
    }

    /// Executa validação (build/lint/testes) em container Docker restrito (`--network=none`) ou processo local.
    pub async fn run_validation(
        &self,
        worktree: &Path,
        program: &str,
        args: &[&str],
    ) -> Result<ValidationResult> {
        let start = Instant::now();
        let out = match &self.runner {
            SandboxRunner::LocalProcess => {
                Command::new(program)
                    .current_dir(worktree)
                    .args(args)
                    .output()
                    .await
                    .with_context(|| format!("falha ao executar {program} no sandbox local"))?
            }
            SandboxRunner::DockerContainer { image } => {
                let mount = format!("{}:/workspace", worktree.display());
                let mut cmd = Command::new("docker");
                cmd.args([
                    "run",
                    "--rm",
                    "--network=none",
                    "--memory=2g",
                    "--cpus=2",
                    "-v",
                    &mount,
                    "-w",
                    "/workspace",
                    image,
                    program,
                ])
                .args(args);
                cmd.output()
                    .await
                    .context("falha ao executar container Docker do sandbox")?
            }
        };

        let elapsed = start.elapsed().as_secs_f32();
        let combined = format!(
            "{}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        let log_lines: Vec<String> = combined
            .lines()
            .filter(|l| !l.trim().is_empty())
            .take(80)
            .map(ToOwned::to_owned)
            .collect();

        let (diff_text, files_touched, lines_added, lines_removed) = self
            .inspect_diff(worktree)
            .await
            .unwrap_or_else(|_| (String::new(), Vec::new(), 0, 0));

        let passed = out.status.success();
        Ok(ValidationResult {
            passed,
            exit_code: out.status.code().unwrap_or(-1),
            log_lines,
            diff_text,
            summary: PatchSummary {
                files_touched,
                lines_added,
                lines_removed,
                clippy_passed: passed,
                tests_passed: usize::from(passed),
                tests_failed: usize::from(!passed),
                duration_secs: elapsed,
            },
        })
    }

    /// Loop controlado de autocorreção: consulta o agente BYOS → valida no sandbox →
    /// se falhar, retroalimenta o erro até `max_attempts`.
    #[allow(clippy::too_many_arguments)]
    pub async fn run_remediation_loop(
        &self,
        orchestrator: &ProviderOrchestrator,
        incident_id: &str,
        worktree: &Path,
        initial_prompt: &str,
        validation_program: &str,
        validation_args: &[&str],
        max_attempts: u32,
    ) -> Result<RemediationReport> {
        let mut prompt = initial_prompt.to_owned();
        let mut last_provider = None;
        let mut last_validation = None;

        for attempt in 1..=max_attempts.max(1) {
            info!(incident = %incident_id, attempt, max_attempts, "iniciando tentativa de correção");
            let agent_out = orchestrator
                .run_with_fallback(AgentTaskRequest {
                    incident_id: incident_id.to_owned(),
                    worktree_dir: worktree.to_path_buf(),
                    prompt: prompt.clone(),
                })
                .await?;
            last_provider = Some(agent_out.provider_id);

            let val = self
                .run_validation(worktree, validation_program, validation_args)
                .await?;

            if val.passed {
                return Ok(RemediationReport {
                    attempts_used: attempt,
                    succeeded: true,
                    provider_used: last_provider,
                    validation: val,
                });
            }

            warn!(incident = %incident_id, attempt, exit = val.exit_code, "validação falhou; retroalimentando erro");
            let tail = val
                .log_lines
                .iter()
                .rev()
                .take(25)
                .cloned()
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect::<Vec<_>>()
                .join("\n");

            prompt = format!(
                "{initial_prompt}\n\nTentativa anterior ({attempt}/{max_attempts}) falhou com exit {}.\nSaída do sandbox:\n{tail}\nCorrija mantendo o patch mínimo.",
                val.exit_code
            );
            last_validation = Some(val);
        }

        let validation = last_validation.expect("ao menos uma tentativa executada");
        Ok(RemediationReport {
            attempts_used: max_attempts.max(1),
            succeeded: false,
            provider_used: last_provider,
            validation,
        })
    }
}

/// Normaliza um ID de incidente para nome limpo de branch/diretório (ex.: `#1042` → `fix/1042`).
pub fn sanitize_branch_name(incident_id: &str) -> String {
    let cleaned = sanitize_identifier(incident_id);
    format!("fix/{cleaned}")
}

fn sanitize_identifier(raw: &str) -> String {
    let mut out = String::new();
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() {
        "incident".into()
    } else {
        trimmed.to_owned()
    }
}

pub fn parse_git_porcelain_paths(output: &str) -> Vec<String> {
    output
        .lines()
        .filter_map(|line| {
            let path = line.get(3..)?.trim();
            if path.is_empty() {
                None
            } else if let Some((_, new_path)) = path.split_once(" -> ") {
                Some(new_path.trim().to_owned())
            } else {
                Some(path.to_owned())
            }
        })
        .collect()
}

/// Faz parse da saída de `git diff --numstat` (`added\tremoved\tpath`).
pub fn parse_git_numstat(output: &str) -> (Vec<String>, usize, usize) {
    let mut files = Vec::new();
    let mut total_add = 0usize;
    let mut total_del = 0usize;

    for line in output.lines() {
        let mut parts = line.split('\t');
        let (Some(a), Some(d), Some(path)) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        total_add += a.parse::<usize>().unwrap_or(0);
        total_del += d.parse::<usize>().unwrap_or(0);
        files.push(path.to_owned());
    }

    (files, total_add, total_del)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_git_numstat_correctly() {
        let raw = "5\t2\tsrc/http/retry.rs\n4\t0\ttests/retry_test.rs\n-\t-\tassets/logo.png\n";
        let (files, add, del) = parse_git_numstat(raw);
        assert_eq!(files.len(), 3);
        assert_eq!(files[0], "src/http/retry.rs");
        assert_eq!(add, 9);
        assert_eq!(del, 2);
    }

    #[test]
    fn sanitizes_branch_names_without_leading_dashes() {
        assert_eq!(sanitize_branch_name("#1042"), "fix/1042");
        assert_eq!(sanitize_branch_name("INC-1042 / auth"), "fix/inc-1042-auth");
    }

    #[test]
    fn detects_untracked_and_renamed_paths_in_porcelain() {
        let raw = "?? migrations/003_new.sql\n M src/main.rs\nR  old.rs -> auth/new.rs\n";
        let paths = parse_git_porcelain_paths(raw);
        assert_eq!(paths, vec!["migrations/003_new.sql", "src/main.rs", "auth/new.rs"]);
    }
}
