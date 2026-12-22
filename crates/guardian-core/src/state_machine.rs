use crate::models::{Incident, IncidentState};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum StateTransitionError {
    #[error("transição inválida de {from:?} para {to:?}")]
    Invalid {
        from: IncidentState,
        to: IncidentState,
    },
    #[error("limite de tentativas atingido ({attempts}/{max_attempts}); incidente deve ser escalado")]
    RetryLimitReached { attempts: u32, max_attempts: u32 },
}

pub struct Transition;

impl Transition {
    pub fn apply(incident: &mut Incident, next: IncidentState) -> Result<(), StateTransitionError> {
        let valid = matches!(
            (incident.state, next),
            (IncidentState::Observed, IncidentState::Triaged)
                | (IncidentState::Triaged, IncidentState::Diagnosing)
                | (IncidentState::Triaged, IncidentState::Escalated)
                | (IncidentState::Diagnosing, IncidentState::Patching)
                | (IncidentState::Diagnosing, IncidentState::Escalated)
                | (IncidentState::Patching, IncidentState::Validating)
                | (IncidentState::Patching, IncidentState::Escalated)
                | (IncidentState::Validating, IncidentState::Patching)
                | (IncidentState::Validating, IncidentState::PrOpened)
                | (IncidentState::Validating, IncidentState::Escalated)
                | (IncidentState::PrOpened, IncidentState::WaitingReview)
                | (IncidentState::PrOpened, IncidentState::Merged)
                | (IncidentState::PrOpened, IncidentState::Patching)
                | (IncidentState::PrOpened, IncidentState::Escalated)
                | (IncidentState::WaitingReview, IncidentState::Merged)
                | (IncidentState::WaitingReview, IncidentState::Rejected)
                | (IncidentState::WaitingReview, IncidentState::Patching)
                | (IncidentState::WaitingReview, IncidentState::Escalated)
        );

        if !valid {
            return Err(StateTransitionError::Invalid {
                from: incident.state,
                to: next,
            });
        }

        if next == IncidentState::Patching {
            if incident.attempts >= incident.max_attempts {
                return Err(StateTransitionError::RetryLimitReached {
                    attempts: incident.attempts,
                    max_attempts: incident.max_attempts,
                });
            }
            incident.attempts += 1;
        }

        incident.state = next;
        incident.updated_at = chrono::Utc::now();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{RiskLevel, Severity};

    fn sample_incident() -> Incident {
        let now = chrono::Utc::now();
        Incident {
            id: "INC-1042".into(),
            repo_id: "repo-1".into(),
            repo_name: "acme/payments-api".into(),
            fingerprint: Incident::compute_fingerprint("acme/payments-api", "ci", "overflow"),
            title: "retry_backoff overflow".into(),
            source: "ci".into(),
            severity: Severity::High,
            risk: RiskLevel::Low,
            state: IncidentState::Observed,
            attempts: 0,
            max_attempts: 2,
            pr_number: None,
            branch: None,
            assigned_account: None,
            root_cause: None,
            diff_preview: None,
            created_at: now,
            updated_at: now,
        }
    }

    #[test]
    fn enforces_happy_path_through_review_checkpoint() {
        let mut inc = sample_incident();
        Transition::apply(&mut inc, IncidentState::Triaged).unwrap();
        Transition::apply(&mut inc, IncidentState::Diagnosing).unwrap();
        Transition::apply(&mut inc, IncidentState::Patching).unwrap();
        Transition::apply(&mut inc, IncidentState::Validating).unwrap();
        Transition::apply(&mut inc, IncidentState::PrOpened).unwrap();
        Transition::apply(&mut inc, IncidentState::WaitingReview).unwrap();
        Transition::apply(&mut inc, IncidentState::Merged).unwrap();
        assert_eq!(inc.state, IncidentState::Merged);
        assert_eq!(inc.attempts, 1);
    }

    #[test]
    fn blocks_infinite_retry_loops() {
        let mut inc = sample_incident();
        Transition::apply(&mut inc, IncidentState::Triaged).unwrap();
        Transition::apply(&mut inc, IncidentState::Diagnosing).unwrap();
        Transition::apply(&mut inc, IncidentState::Patching).unwrap();
        Transition::apply(&mut inc, IncidentState::Validating).unwrap();
        Transition::apply(&mut inc, IncidentState::Patching).unwrap();
        Transition::apply(&mut inc, IncidentState::Validating).unwrap();
        let err = Transition::apply(&mut inc, IncidentState::Patching).unwrap_err();
        assert!(matches!(err, StateTransitionError::RetryLimitReached { .. }));
    }
}
