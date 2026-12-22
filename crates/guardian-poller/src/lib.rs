pub mod pr;

pub use pr::{format_pr_body, CreatedPr, GitHubPrClient, MergeMethod, PrHealth};

use anyhow::Result;
use chrono::Utc;
use guardian_core::{Incident, IncidentState, Repository, RiskLevel, Severity};
use reqwest::{header, Client, StatusCode};
use serde::Deserialize;
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct PollOutcome {
    pub status_code: u16,
    pub not_modified: bool,
    pub new_etag: Option<String>,
    pub next_interval_secs: u64,
    pub detected_incidents: Vec<Incident>,
    pub rate_limit_remaining: Option<u32>,
}

/// Poller inteligente com suporte a `ETag` / `If-None-Match` (`304 Not Modified`) e backoff exponencial.
#[derive(Clone)]
pub struct SmartPoller {
    client: Client,
    api_base: String,
    min_interval_secs: u64,
    max_interval_secs: u64,
}

impl SmartPoller {
    pub fn new(min_interval_secs: u64, max_interval_secs: u64) -> Result<Self> {
        Self::with_api_base(min_interval_secs, max_interval_secs, "https://api.github.com")
    }

    pub fn with_api_base(
        min_interval_secs: u64,
        max_interval_secs: u64,
        api_base: impl Into<String>,
    ) -> Result<Self> {
        let client = Client::builder()
            .user_agent("RepoGuardian/0.5 (100% Rust)")
            .timeout(Duration::from_secs(15))
            .build()?;

        Ok(Self {
            client,
            api_base: api_base.into().trim_end_matches('/').to_owned(),
            min_interval_secs: min_interval_secs.max(5),
            max_interval_secs: max_interval_secs.max(30),
        })
    }

    /// Calcula o próximo intervalo adaptativo: acelera em mudança real, aplica backoff em 304 ou rate-limit.
    pub fn next_backoff(&self, current_secs: u64, status: StatusCode) -> u64 {
        match status {
            StatusCode::OK => self.min_interval_secs,
            StatusCode::NOT_MODIFIED => ((current_secs as f64) * 1.25).round() as u64,
            StatusCode::TOO_MANY_REQUESTS | StatusCode::FORBIDDEN => {
                current_secs.saturating_mul(2)
            }
            _ => current_secs.saturating_mul(2),
        }
        .clamp(self.min_interval_secs, self.max_interval_secs)
    }

    /// Consulta os últimos workflow runs com falha no GitHub usando ETag condicional.
    pub async fn poll_github_ci(
        &self,
        repo: &Repository,
        github_token: Option<&str>,
    ) -> Result<PollOutcome> {
        let url = format!(
            "{}/repos/{}/actions/runs?status=failure&per_page=10",
            self.api_base, repo.full_name
        );

        let mut req = self
            .client
            .get(&url)
            .header(header::ACCEPT, "application/vnd.github+json");

        if let Some(etag) = &repo.etag {
            req = req.header(header::IF_NONE_MATCH, etag);
        }
        if let Some(tok) = github_token {
            req = req.bearer_auth(tok);
        }

        let resp = req.send().await?;
        let status = resp.status();
        let new_etag = resp
            .headers()
            .get(header::ETAG)
            .and_then(|v| v.to_str().ok())
            .map(ToOwned::to_owned)
            .or_else(|| repo.etag.clone());

        let rate_limit_remaining = resp
            .headers()
            .get("x-ratelimit-remaining")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse::<u32>().ok());

        let next_interval_secs = self.next_backoff(repo.poll_interval_secs, status);

        if status == StatusCode::NOT_MODIFIED {
            return Ok(PollOutcome {
                status_code: status.as_u16(),
                not_modified: true,
                new_etag,
                next_interval_secs,
                detected_incidents: Vec::new(),
                rate_limit_remaining,
            });
        }

        if !status.is_success() {
            return Ok(PollOutcome {
                status_code: status.as_u16(),
                not_modified: false,
                new_etag,
                next_interval_secs,
                detected_incidents: Vec::new(),
                rate_limit_remaining,
            });
        }

        let payload: WorkflowRunsResponse = resp.json().await?;
        let now = Utc::now();
        let detected_incidents = payload
            .workflow_runs
            .into_iter()
            .filter(|run| run.conclusion.as_deref() == Some("failure"))
            .map(|run| {
                let norm = format!("{}:{}", run.name, run.head_branch);
                Incident {
                    id: format!("INC-{}", uuid::Uuid::new_v4().to_string()[..6].to_uppercase()),
                    repo_id: repo.id.clone(),
                    repo_name: repo.full_name.clone(),
                    fingerprint: Incident::compute_fingerprint(&repo.full_name, "github-ci", &norm),
                    title: format!("CI falhou: {} ({})", run.name, run.head_branch),
                    source: "github-ci".into(),
                    severity: Severity::High,
                    risk: RiskLevel::Medium,
                    state: IncidentState::Observed,
                    attempts: 0,
                    max_attempts: 3,
                    pr_number: None,
                    branch: Some(run.head_branch),
                    assigned_account: None,
                    root_cause: None,
                    diff_preview: None,
                    created_at: now,
                    updated_at: now,
                }
            })
            .collect();

        Ok(PollOutcome {
            status_code: status.as_u16(),
            not_modified: false,
            new_etag,
            next_interval_secs,
            detected_incidents,
            rate_limit_remaining,
        })
    }
}

#[derive(Debug, Deserialize)]
struct WorkflowRunsResponse {
    workflow_runs: Vec<WorkflowRun>,
}

#[derive(Debug, Deserialize)]
struct WorkflowRun {
    name: String,
    head_branch: String,
    conclusion: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_accelerates_on_change_and_slows_on_304_or_429() {
        let poller = SmartPoller::new(10, 120).unwrap();
        assert_eq!(poller.next_backoff(60, StatusCode::OK), 10);
        assert_eq!(poller.next_backoff(20, StatusCode::NOT_MODIFIED), 25);
        assert_eq!(poller.next_backoff(40, StatusCode::TOO_MANY_REQUESTS), 80);
        assert_eq!(poller.next_backoff(90, StatusCode::TOO_MANY_REQUESTS), 120);
    }
}
