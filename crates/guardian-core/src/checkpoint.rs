use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::{oneshot, Mutex};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReviewDecision {
    ApproveAndMerge,
    RejectPatch,
    TakeOverManual,
}

/// Gerencia checkpoints pré-merge pendentes via `tokio::sync::oneshot`.
/// O estado também é persistido no SQLite (WAL) pelo caller para sobreviver a reinícios.
#[derive(Clone, Default)]
pub struct CheckpointBroker {
    pending: Arc<Mutex<HashMap<String, oneshot::Sender<ReviewDecision>>>>,
}

impl CheckpointBroker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registra uma espera pré-merge para `incident_id` e devolve o receptor que suspende o agente.
    pub async fn register(&self, incident_id: impl Into<String>) -> oneshot::Receiver<ReviewDecision> {
        let (tx, rx) = oneshot::channel();
        self.pending.lock().await.insert(incident_id.into(), tx);
        rx
    }

    /// Envia a decisão humana vinda da UI (ou CLI) para destravar o daemon.
    pub async fn decide(&self, incident_id: &str, decision: ReviewDecision) -> bool {
        if let Some(tx) = self.pending.lock().await.remove(incident_id) {
            tx.send(decision).is_ok()
        } else {
            false
        }
    }

    pub async fn pending_ids(&self) -> Vec<String> {
        self.pending.lock().await.keys().cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn suspends_and_resumes_on_human_approval() {
        let broker = CheckpointBroker::new();
        let rx = broker.register("INC-1042").await;

        let b2 = broker.clone();
        tokio::spawn(async move {
            assert!(b2.decide("INC-1042", ReviewDecision::ApproveAndMerge).await);
        });

        let decision = rx.await.expect("checkpoint should resolve");
        assert_eq!(decision, ReviewDecision::ApproveAndMerge);
    }
}
