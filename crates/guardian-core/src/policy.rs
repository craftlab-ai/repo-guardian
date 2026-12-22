use crate::models::{PatchSummary, RiskLevel};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RiskPolicy {
    pub max_retries: u32,
    pub max_files_for_low_risk: usize,
    pub require_human_review_before_merge: bool,
    pub sensitive_path_prefixes: Vec<String>,
}

impl Default for RiskPolicy {
    fn default() -> Self {
        Self {
            max_retries: 3,
            max_files_for_low_risk: 3,
            require_human_review_before_merge: true,
            sensitive_path_prefixes: vec![
                "migrations/".into(),
                "auth/".into(),
                "infra/".into(),
                ".github/workflows/".into(),
                "Cargo.toml".into(),
            ],
        }
    }
}

impl RiskPolicy {
    pub fn evaluate_patch(&self, patch: &PatchSummary) -> RiskLevel {
        let touches_sensitive = patch.files_touched.iter().any(|path| {
            self.sensitive_path_prefixes
                .iter()
                .any(|prefix| path.starts_with(prefix) || path == prefix)
        });

        if touches_sensitive || patch.tests_failed > 0 || !patch.clippy_passed {
            return RiskLevel::High;
        }

        if patch.files_touched.len() <= self.max_files_for_low_risk
            && (patch.lines_added + patch.lines_removed) <= 120
        {
            RiskLevel::Low
        } else {
            RiskLevel::Medium
        }
    }

    pub fn requires_checkpoint(&self, risk: RiskLevel) -> bool {
        self.require_human_review_before_merge || risk != RiskLevel::Low
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_migrations_as_high_risk() {
        let policy = RiskPolicy::default();
        let patch = PatchSummary {
            files_touched: vec!["migrations/002_unique_idx.sql".into()],
            lines_added: 4,
            lines_removed: 1,
            clippy_passed: true,
            tests_passed: 50,
            tests_failed: 0,
            duration_secs: 4.2,
        };
        assert_eq!(policy.evaluate_patch(&patch), RiskLevel::High);
        assert!(policy.requires_checkpoint(RiskLevel::High));
    }

    #[test]
    fn small_clean_patch_is_low_risk() {
        let policy = RiskPolicy::default();
        let patch = PatchSummary {
            files_touched: vec!["src/http/retry.rs".into()],
            lines_added: 5,
            lines_removed: 2,
            clippy_passed: true,
            tests_passed: 142,
            tests_failed: 0,
            duration_secs: 11.4,
        };
        assert_eq!(policy.evaluate_patch(&patch), RiskLevel::Low);
        // Default policy enforces pre-merge review checkpoint
        assert!(policy.requires_checkpoint(RiskLevel::Low));
    }
}
