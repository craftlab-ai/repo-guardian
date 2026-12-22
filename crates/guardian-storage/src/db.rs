use anyhow::Result;
use chrono::{DateTime, Utc};
use guardian_core::{AuditEvent, Incident, IncidentState, Repository, RiskLevel, Severity};
use sqlx::{
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous},
    Row, SqlitePool,
};
use std::path::Path;
use std::str::FromStr;

const SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS repositories (
    id TEXT PRIMARY KEY,
    provider TEXT NOT NULL,
    full_name TEXT NOT NULL UNIQUE,
    default_branch TEXT NOT NULL,
    etag TEXT,
    poll_interval_secs INTEGER NOT NULL DEFAULT 30,
    last_status_code INTEGER,
    last_polled_at TEXT,
    require_review_before_merge INTEGER NOT NULL DEFAULT 1
);

CREATE TABLE IF NOT EXISTS incidents (
    id TEXT PRIMARY KEY,
    repo_id TEXT NOT NULL,
    repo_name TEXT NOT NULL,
    fingerprint TEXT NOT NULL UNIQUE,
    title TEXT NOT NULL,
    source TEXT NOT NULL,
    severity TEXT NOT NULL,
    risk TEXT NOT NULL,
    state TEXT NOT NULL,
    attempts INTEGER NOT NULL DEFAULT 0,
    max_attempts INTEGER NOT NULL DEFAULT 3,
    pr_number INTEGER,
    branch TEXT,
    assigned_account TEXT,
    root_cause TEXT,
    diff_preview TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    FOREIGN KEY (repo_id) REFERENCES repositories(id)
);

CREATE TABLE IF NOT EXISTS audit_events (
    id TEXT PRIMARY KEY,
    incident_id TEXT NOT NULL,
    actor TEXT NOT NULL,
    event_type TEXT NOT NULL,
    message TEXT NOT NULL,
    created_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_incidents_state ON incidents(state);
CREATE INDEX IF NOT EXISTS idx_audit_incident ON audit_events(incident_id);
"#;

#[derive(Clone)]
pub struct Storage {
    pool: SqlitePool,
}

impl Storage {
    /// Abre (ou cria) o banco SQLite local em modo WAL (seguro para caminhos Windows com espaço/#/%).
    pub async fn connect_file(path: impl AsRef<Path>) -> Result<Self> {
        let opts = SqliteConnectOptions::new()
            .filename(path.as_ref())
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Normal)
            .foreign_keys(true);
        Self::connect_with_options(opts).await
    }

    pub async fn connect_in_memory() -> Result<Self> {
        let opts = SqliteConnectOptions::from_str("sqlite::memory:")?
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Normal)
            .foreign_keys(true);
        Self::connect_with_options(opts).await
    }

    async fn connect_with_options(opts: SqliteConnectOptions) -> Result<Self> {
        let pool = SqlitePoolOptions::new()
            .max_connections(4)
            .connect_with(opts)
            .await?;

        sqlx::raw_sql(SCHEMA_SQL).execute(&pool).await?;
        Ok(Self { pool })
    }

    pub async fn upsert_repository(&self, repo: &Repository) -> Result<()> {
        sqlx::query(
            r#"
            INSERT INTO repositories
                (id, provider, full_name, default_branch, etag, poll_interval_secs, last_status_code, last_polled_at, require_review_before_merge)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
            ON CONFLICT(full_name) DO UPDATE SET
                etag = excluded.etag,
                poll_interval_secs = excluded.poll_interval_secs,
                last_status_code = excluded.last_status_code,
                last_polled_at = excluded.last_polled_at,
                require_review_before_merge = excluded.require_review_before_merge
            "#,
        )
        .bind(&repo.id)
        .bind(&repo.provider)
        .bind(&repo.full_name)
        .bind(&repo.default_branch)
        .bind(&repo.etag)
        .bind(repo.poll_interval_secs as i64)
        .bind(repo.last_status_code.map(|c| c as i64))
        .bind(repo.last_polled_at.map(|t| t.to_rfc3339()))
        .bind(if repo.require_review_before_merge { 1 } else { 0 })
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn delete_repository(&self, repo_id: &str) -> Result<()> {
        sqlx::query("DELETE FROM incidents WHERE repo_id = ?1")
            .bind(repo_id)
            .execute(&self.pool)
            .await?;
        sqlx::query("DELETE FROM repositories WHERE id = ?1")
            .bind(repo_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn list_repositories(&self) -> Result<Vec<Repository>> {
        let rows = sqlx::query(
            "SELECT id, provider, full_name, default_branch, etag, poll_interval_secs, last_status_code, last_polled_at, require_review_before_merge FROM repositories ORDER BY full_name",
        )
        .fetch_all(&self.pool)
        .await?;

        let mut repos = Vec::with_capacity(rows.len());
        for row in rows {
            let last_polled: Option<String> = row.get("last_polled_at");
            let status: Option<i64> = row.get("last_status_code");
            repos.push(Repository {
                id: row.get("id"),
                provider: row.get("provider"),
                full_name: row.get("full_name"),
                default_branch: row.get("default_branch"),
                etag: row.get("etag"),
                poll_interval_secs: row.get::<i64, _>("poll_interval_secs") as u64,
                last_status_code: status.map(|s| s as u16),
                last_polled_at: last_polled
                    .and_then(|s| DateTime::parse_from_rfc3339(&s).ok())
                    .map(|dt| dt.with_timezone(&Utc)),
                require_review_before_merge: row.get::<i64, _>("require_review_before_merge") != 0,
            });
        }
        Ok(repos)
    }

    /// Insere um novo incidente se o `fingerprint` ainda não existir (deduplicação idempotente).
    /// Retorna `true` se foi criado agora, `false` se já existia.
    pub async fn insert_incident_if_new(&self, inc: &Incident) -> Result<bool> {
        let res = sqlx::query(
            r#"
            INSERT OR IGNORE INTO incidents
                (id, repo_id, repo_name, fingerprint, title, source, severity, risk, state, attempts, max_attempts, pr_number, branch, assigned_account, root_cause, diff_preview, created_at, updated_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)
            "#,
        )
        .bind(&inc.id)
        .bind(&inc.repo_id)
        .bind(&inc.repo_name)
        .bind(&inc.fingerprint)
        .bind(&inc.title)
        .bind(&inc.source)
        .bind(inc.severity.as_str())
        .bind(inc.risk.as_str())
        .bind(inc.state.as_str())
        .bind(inc.attempts as i64)
        .bind(inc.max_attempts as i64)
        .bind(inc.pr_number.map(|n| n as i64))
        .bind(&inc.branch)
        .bind(&inc.assigned_account)
        .bind(&inc.root_cause)
        .bind(&inc.diff_preview)
        .bind(inc.created_at.to_rfc3339())
        .bind(inc.updated_at.to_rfc3339())
        .execute(&self.pool)
        .await?;
        Ok(res.rows_affected() > 0)
    }

    pub async fn update_incident_state(
        &self,
        incident_id: &str,
        state: IncidentState,
        attempts: u32,
        pr_number: Option<u64>,
    ) -> Result<()> {
        sqlx::query(
            "UPDATE incidents SET state = ?1, attempts = ?2, pr_number = COALESCE(?3, pr_number), updated_at = ?4 WHERE id = ?5",
        )
        .bind(state.as_str())
        .bind(attempts as i64)
        .bind(pr_number.map(|n| n as i64))
        .bind(Utc::now().to_rfc3339())
        .bind(incident_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn update_incident_patch(
        &self,
        incident_id: &str,
        branch: &str,
        diff_preview: &str,
        risk: RiskLevel,
        assigned_account: Option<&str>,
    ) -> Result<()> {
        sqlx::query(
            "UPDATE incidents SET branch = ?1, diff_preview = ?2, risk = ?3, assigned_account = COALESCE(?4, assigned_account), updated_at = ?5 WHERE id = ?6",
        )
        .bind(branch)
        .bind(diff_preview)
        .bind(risk.as_str())
        .bind(assigned_account)
        .bind(Utc::now().to_rfc3339())
        .bind(incident_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn list_incidents(&self) -> Result<Vec<Incident>> {
        let rows = sqlx::query(
            "SELECT id, repo_id, repo_name, fingerprint, title, source, severity, risk, state, attempts, max_attempts, pr_number, branch, assigned_account, root_cause, diff_preview, created_at, updated_at FROM incidents ORDER BY updated_at DESC",
        )
        .fetch_all(&self.pool)
        .await?;

        let mut list = Vec::with_capacity(rows.len());
        for row in rows {
            let risk_s: String = row.get("risk");
            let risk = match risk_s.as_str() {
                "HIGH" => RiskLevel::High,
                "MEDIUM" => RiskLevel::Medium,
                _ => RiskLevel::Low,
            };
            let state_s: String = row.get("state");
            let created_s: String = row.get("created_at");
            let updated_s: String = row.get("updated_at");
            let pr_num: Option<i64> = row.get("pr_number");

            list.push(Incident {
                id: row.get("id"),
                repo_id: row.get("repo_id"),
                repo_name: row.get("repo_name"),
                fingerprint: row.get("fingerprint"),
                title: row.get("title"),
                source: row.get("source"),
                severity: Severity::from_db(row.get::<String, _>("severity").as_str()),
                risk,
                state: IncidentState::from_db(&state_s).unwrap_or(IncidentState::Observed),
                attempts: row.get::<i64, _>("attempts") as u32,
                max_attempts: row.get::<i64, _>("max_attempts") as u32,
                pr_number: pr_num.map(|n| n as u64),
                branch: row.get("branch"),
                assigned_account: row.get("assigned_account"),
                root_cause: row.get("root_cause"),
                diff_preview: row.get("diff_preview"),
                created_at: DateTime::parse_from_rfc3339(&created_s)
                    .map(|dt| dt.with_timezone(&Utc))
                    .unwrap_or_else(|_| Utc::now()),
                updated_at: DateTime::parse_from_rfc3339(&updated_s)
                    .map(|dt| dt.with_timezone(&Utc))
                    .unwrap_or_else(|_| Utc::now()),
            });
        }
        Ok(list)
    }

    /// Recupera todos os incidentes que estavam em `WAITING_REVIEW` após reinício do app.
    pub async fn list_waiting_review(&self) -> Result<Vec<Incident>> {
        Ok(self
            .list_incidents()
            .await?
            .into_iter()
            .filter(|i| i.state == IncidentState::WaitingReview)
            .collect())
    }

    pub async fn append_audit(&self, event: &AuditEvent) -> Result<()> {
        sqlx::query(
            "INSERT INTO audit_events (id, incident_id, actor, event_type, message, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        )
        .bind(&event.id)
        .bind(&event.incident_id)
        .bind(&event.actor)
        .bind(&event.event_type)
        .bind(&event.message)
        .bind(event.created_at.to_rfc3339())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn list_recent_audit(&self, limit: i64) -> Result<Vec<AuditEvent>> {
        let rows = sqlx::query(
            "SELECT id, incident_id, actor, event_type, message, created_at FROM audit_events ORDER BY created_at DESC LIMIT ?1",
        )
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;

        let mut events = Vec::with_capacity(rows.len());
        for row in rows {
            let created_s: String = row.get("created_at");
            events.push(AuditEvent {
                id: row.get("id"),
                incident_id: row.get("incident_id"),
                actor: row.get("actor"),
                event_type: row.get("event_type"),
                message: row.get("message"),
                created_at: DateTime::parse_from_rfc3339(&created_s)
                    .map(|dt| dt.with_timezone(&Utc))
                    .unwrap_or_else(|_| Utc::now()),
            });
        }
        Ok(events)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn deduplicates_incidents_and_recovers_waiting_review() {
        let store = Storage::connect_in_memory().await.unwrap();
        let repo = Repository {
            id: "repo-1".into(),
            provider: "github".into(),
            full_name: "acme/payments-api".into(),
            default_branch: "main".into(),
            etag: Some("W/\"abc123\"".into()),
            poll_interval_secs: 15,
            last_status_code: Some(304),
            last_polled_at: Some(Utc::now()),
            require_review_before_merge: true,
        };
        store.upsert_repository(&repo).await.unwrap();

        let now = Utc::now();
        let inc = Incident {
            id: "INC-1042".into(),
            repo_id: repo.id.clone(),
            repo_name: repo.full_name.clone(),
            fingerprint: Incident::compute_fingerprint(&repo.full_name, "ci", "overflow u64"),
            title: "retry_backoff overflow".into(),
            source: "ci".into(),
            severity: Severity::High,
            risk: RiskLevel::Low,
            state: IncidentState::Observed,
            attempts: 0,
            max_attempts: 3,
            pr_number: None,
            branch: None,
            assigned_account: None,
            root_cause: None,
            diff_preview: None,
            created_at: now,
            updated_at: now,
        };

        assert!(store.insert_incident_if_new(&inc).await.unwrap());
        assert!(!store.insert_incident_if_new(&inc).await.unwrap());

        store
            .update_incident_state(&inc.id, IncidentState::WaitingReview, 2, Some(389))
            .await
            .unwrap();

        let pending = store.list_waiting_review().await.unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].pr_number, Some(389));
    }

    #[tokio::test]
    async fn connects_file_with_spaces_and_deletes_repository() {
        let dir = std::env::temp_dir().join(format!(
            "repo guardian #space %test {}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("guardian.db");

        let store = Storage::connect_file(&db).await.unwrap();
        let repo = Repository {
            id: "r-del".into(),
            provider: "github".into(),
            full_name: "acme/delete-me".into(),
            default_branch: "main".into(),
            etag: None,
            poll_interval_secs: 30,
            last_status_code: None,
            last_polled_at: None,
            require_review_before_merge: true,
        };
        store.upsert_repository(&repo).await.unwrap();
        assert_eq!(store.list_repositories().await.unwrap().len(), 1);

        store.delete_repository("r-del").await.unwrap();
        assert!(store.list_repositories().await.unwrap().is_empty());

        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
