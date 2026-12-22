use anyhow::{bail, Result};
use guardian_core::{Incident, PatchSummary, RiskLevel};
use reqwest::{header, Client};
use serde::{Deserialize, Serialize};
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct CreatedPr {
    pub number: u64,
    pub html_url: String,
}

#[derive(Debug, Clone)]
pub struct PrHealth {
    pub state: String,
    pub mergeable: Option<bool>,
    pub mergeable_state: Option<String>,
    pub checks_green: bool,
}

#[derive(Debug, Clone, Copy)]
pub enum MergeMethod {
    Squash,
    Merge,
    Rebase,
}

impl MergeMethod {
    fn as_str(&self) -> &'static str {
        match self {
            Self::Squash => "squash",
            Self::Merge => "merge",
            Self::Rebase => "rebase",
        }
    }
}

/// Cliente REST 100% Rust (reqwest + rustls) para o ciclo completo de Pull Requests no GitHub:
/// abertura estruturada, verificação de CI/mergeability, merge após checkpoint e fechamento em rejeição.
pub struct GitHubPrClient {
    client: Client,
    api_base: String,
}

impl GitHubPrClient {
    pub fn new() -> Result<Self> {
        let client = Client::builder()
            .user_agent("RepoGuardian/0.3 (100% Rust)")
            .timeout(Duration::from_secs(20))
            .build()?;
        Ok(Self {
            client,
            api_base: "https://api.github.com".into(),
        })
    }

    pub async fn open_pull_request(
        &self,
        repo_full_name: &str,
        token: &str,
        head_branch: &str,
        base_branch: &str,
        title: &str,
        body: &str,
    ) -> Result<CreatedPr> {
        #[derive(Serialize)]
        struct CreatePrReq<'a> {
            title: &'a str,
            head: &'a str,
            base: &'a str,
            body: &'a str,
        }

        #[derive(Deserialize)]
        struct CreatePrResp {
            number: u64,
            html_url: String,
        }

        let url = format!("{}/repos/{repo_full_name}/pulls", self.api_base);
        let resp = self
            .client
            .post(&url)
            .bearer_auth(token)
            .header(header::ACCEPT, "application/vnd.github+json")
            .json(&CreatePrReq {
                title,
                head: head_branch,
                base: base_branch,
                body,
            })
            .send()
            .await?;

        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            bail!("falha ao abrir PR ({status}): {text}");
        }

        let parsed: CreatePrResp = resp.json().await?;
        Ok(CreatedPr {
            number: parsed.number,
            html_url: parsed.html_url,
        })
    }

    pub async fn check_pr_health(
        &self,
        repo_full_name: &str,
        token: &str,
        pr_number: u64,
    ) -> Result<PrHealth> {
        #[derive(Deserialize)]
        struct PrResp {
            state: String,
            mergeable: Option<bool>,
            mergeable_state: Option<String>,
            head: PrHead,
        }
        #[derive(Deserialize)]
        struct PrHead {
            sha: String,
        }
        #[derive(Deserialize)]
        struct CombinedStatus {
            state: String,
        }

        let url = format!("{}/repos/{repo_full_name}/pulls/{pr_number}", self.api_base);
        let resp = self
            .client
            .get(&url)
            .bearer_auth(token)
            .header(header::ACCEPT, "application/vnd.github+json")
            .send()
            .await?;

        if !resp.status().is_success() {
            bail!("falha ao consultar PR #{pr_number}: HTTP {}", resp.status());
        }
        let pr: PrResp = resp.json().await?;

        let status_url = format!(
            "{}/repos/{repo_full_name}/commits/{}/status",
            self.api_base, pr.head.sha
        );
        let checks_green = match self
            .client
            .get(&status_url)
            .bearer_auth(token)
            .header(header::ACCEPT, "application/vnd.github+json")
            .send()
            .await
        {
            Ok(r) if r.status().is_success() => r
                .json::<CombinedStatus>()
                .await
                .map(|c| c.state == "success")
                .unwrap_or(false),
            _ => false,
        };

        Ok(PrHealth {
            state: pr.state,
            mergeable: pr.mergeable,
            mergeable_state: pr.mergeable_state,
            checks_green,
        })
    }

    pub async fn merge_pull_request(
        &self,
        repo_full_name: &str,
        token: &str,
        pr_number: u64,
        commit_title: &str,
        method: MergeMethod,
    ) -> Result<()> {
        #[derive(Serialize)]
        struct MergeReq<'a> {
            commit_title: &'a str,
            merge_method: &'a str,
        }

        let url = format!(
            "{}/repos/{repo_full_name}/pulls/{pr_number}/merge",
            self.api_base
        );
        let resp = self
            .client
            .put(&url)
            .bearer_auth(token)
            .header(header::ACCEPT, "application/vnd.github+json")
            .json(&MergeReq {
                commit_title,
                merge_method: method.as_str(),
            })
            .send()
            .await?;

        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            bail!("falha ao executar merge do PR #{pr_number} ({status}): {text}");
        }
        Ok(())
    }

    pub async fn close_pull_request(
        &self,
        repo_full_name: &str,
        token: &str,
        pr_number: u64,
    ) -> Result<()> {
        #[derive(Serialize)]
        struct CloseReq<'a> {
            state: &'a str,
        }

        let url = format!("{}/repos/{repo_full_name}/pulls/{pr_number}", self.api_base);
        let resp = self
            .client
            .patch(&url)
            .bearer_auth(token)
            .header(header::ACCEPT, "application/vnd.github+json")
            .json(&CloseReq { state: "closed" })
            .send()
            .await?;

        if !resp.status().is_success() {
            bail!("falha ao fechar PR #{pr_number}: HTTP {}", resp.status());
        }
        Ok(())
    }
}

/// Gera a descrição auditável padrão de um PR aberto pelo RepoGuardian.
pub fn format_pr_body(
    incident: &Incident,
    summary: &PatchSummary,
    risk: RiskLevel,
    provider_used: &str,
) -> String {
    let files = if summary.files_touched.is_empty() {
        "- (nenhum arquivo listado)".into()
    } else {
        summary
            .files_touched
            .iter()
            .map(|f| format!("- `{f}`"))
            .collect::<Vec<_>>()
            .join("\n")
    };

    format!(
        "## RepoGuardian · Correção Automatizada ({id})\n\n\
         - **Problema detectado:** {title}\n\
         - **Causa raiz:** {cause}\n\
         - **Provedor BYOS:** `{provider_used}`\n\
         - **Nível de risco:** `{risk}`\n\n\
         ### Arquivos alterados (+{add} / -{del})\n\
         {files}\n\n\
         ### Evidência do Sandbox\n\
         - Lint/Clippy: `{clippy}`\n\
         - Testes: `{passed}` passaram, `{failed}` falharam ({dur:.1}s)\n",
        id = incident.id,
        title = incident.title,
        cause = incident.root_cause.as_deref().unwrap_or("diagnóstico local"),
        risk = risk.as_str(),
        add = summary.lines_added,
        del = summary.lines_removed,
        clippy = if summary.clippy_passed { "PASS" } else { "FAIL" },
        passed = summary.tests_passed,
        failed = summary.tests_failed,
        dur = summary.duration_secs,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use guardian_core::{IncidentState, Severity};

    #[test]
    fn formats_auditable_pr_body() {
        let now = Utc::now();
        let inc = Incident {
            id: "#1042".into(),
            repo_id: "r1".into(),
            repo_name: "acme/payments-api".into(),
            fingerprint: "fp".into(),
            title: "retry_backoff overflow".into(),
            source: "github-ci".into(),
            severity: Severity::High,
            risk: RiskLevel::Low,
            state: IncidentState::PrOpened,
            attempts: 2,
            max_attempts: 3,
            pr_number: None,
            branch: Some("fix/inc-1042".into()),
            assigned_account: Some("claude".into()),
            root_cause: Some("pow() sem saturação".into()),
            diff_preview: None,
            created_at: now,
            updated_at: now,
        };
        let summary = PatchSummary {
            files_touched: vec!["src/http/retry.rs".into()],
            lines_added: 5,
            lines_removed: 2,
            clippy_passed: true,
            tests_passed: 142,
            tests_failed: 0,
            duration_secs: 11.4,
        };
        let body = format_pr_body(&inc, &summary, RiskLevel::Low, "claude-default");
        assert!(body.contains("#1042"));
        assert!(body.contains("src/http/retry.rs"));
        assert!(body.contains("142"));
        assert!(body.contains("LOW"));
    }
}
