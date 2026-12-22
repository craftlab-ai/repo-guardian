use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum OperatingMode {
    Autonomous,
    Manual,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum IncidentState {
    Observed,
    Triaged,
    Diagnosing,
    Patching,
    Validating,
    PrOpened,
    WaitingReview,
    Merged,
    Rejected,
    Escalated,
}

impl IncidentState {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Observed => "OBSERVED",
            Self::Triaged => "TRIAGED",
            Self::Diagnosing => "DIAGNOSING",
            Self::Patching => "PATCHING",
            Self::Validating => "VALIDATING",
            Self::PrOpened => "PR_OPENED",
            Self::WaitingReview => "WAITING_REVIEW",
            Self::Merged => "MERGED",
            Self::Rejected => "REJECTED",
            Self::Escalated => "ESCALATED",
        }
    }

    pub fn from_db(value: &str) -> Option<Self> {
        match value {
            "OBSERVED" => Some(Self::Observed),
            "TRIAGED" => Some(Self::Triaged),
            "DIAGNOSING" => Some(Self::Diagnosing),
            "PATCHING" => Some(Self::Patching),
            "VALIDATING" => Some(Self::Validating),
            "PR_OPENED" => Some(Self::PrOpened),
            "WAITING_REVIEW" => Some(Self::WaitingReview),
            "MERGED" => Some(Self::Merged),
            "REJECTED" => Some(Self::Rejected),
            "ESCALATED" => Some(Self::Escalated),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Severity {
    Critical,
    High,
    Medium,
    Low,
}

impl Severity {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Critical => "CRITICAL",
            Self::High => "HIGH",
            Self::Medium => "MEDIUM",
            Self::Low => "LOW",
        }
    }

    pub fn from_db(v: &str) -> Self {
        match v {
            "CRITICAL" => Self::Critical,
            "HIGH" => Self::High,
            "MEDIUM" => Self::Medium,
            _ => Self::Low,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RiskLevel {
    Low,
    Medium,
    High,
}

impl RiskLevel {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Low => "LOW",
            Self::Medium => "MEDIUM",
            Self::High => "HIGH",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Repository {
    pub id: String,
    pub provider: String,
    pub full_name: String,
    pub default_branch: String,
    pub etag: Option<String>,
    pub poll_interval_secs: u64,
    pub last_status_code: Option<u16>,
    pub last_polled_at: Option<DateTime<Utc>>,
    pub require_review_before_merge: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Incident {
    pub id: String,
    pub repo_id: String,
    pub repo_name: String,
    pub fingerprint: String,
    pub title: String,
    pub source: String,
    pub severity: Severity,
    pub risk: RiskLevel,
    pub state: IncidentState,
    pub attempts: u32,
    pub max_attempts: u32,
    pub pr_number: Option<u64>,
    pub branch: Option<String>,
    pub assigned_account: Option<String>,
    pub root_cause: Option<String>,
    pub diff_preview: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Incident {
    pub fn compute_fingerprint(repo_name: &str, source: &str, normalized_error: &str) -> String {
        let mut hasher = Sha256::new();
        hasher.update(repo_name.as_bytes());
        hasher.update(b"::");
        hasher.update(source.as_bytes());
        hasher.update(b"::");
        hasher.update(normalized_error.trim().as_bytes());
        hex::encode(hasher.finalize())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PatchSummary {
    pub files_touched: Vec<String>,
    pub lines_added: usize,
    pub lines_removed: usize,
    pub clippy_passed: bool,
    pub tests_passed: usize,
    pub tests_failed: usize,
    pub duration_secs: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ByosAccount {
    pub id: String,
    pub cli_name: String,
    pub label: String,
    pub session_path: String,
    pub authenticated: bool,
    pub quota_pct: u8,
    pub locked_by_incident: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditEvent {
    pub id: String,
    pub incident_id: String,
    pub actor: String,
    pub event_type: String,
    pub message: String,
    pub created_at: DateTime<Utc>,
}
