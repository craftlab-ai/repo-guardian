use anyhow::Result;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

const MD_HEADER: &str = "\
# RepoGuardian — Registro Automático de Bugs e Erros

Este documento é atualizado automaticamente pelo **RepoGuardian** sempre que ocorre uma falha de polling, erro de CLI BYOS, quebra no sandbox, conflito de rebase, erro de PR/merge, erro de comando manual ou crash (`panic`).

---
";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ErrorRecord {
    pub timestamp: DateTime<Utc>,
    pub category: String,
    pub incident_id: Option<String>,
    pub repo_name: Option<String>,
    pub summary: String,
    pub details: String,
}

impl ErrorRecord {
    pub fn new(
        category: impl Into<String>,
        incident_id: Option<String>,
        repo_name: Option<String>,
        summary: impl Into<String>,
        details: impl Into<String>,
    ) -> Self {
        Self {
            timestamp: Utc::now(),
            category: category.into(),
            incident_id,
            repo_name,
            summary: summary.into(),
            details: details.into(),
        }
    }

    pub fn to_markdown(&self) -> String {
        let ts = self.timestamp.format("%Y-%m-%d %H:%M:%S UTC");
        let inc = self.incident_id.as_deref().unwrap_or("—");
        let repo = self.repo_name.as_deref().unwrap_or("—");
        let clean_details = self.details.trim();

        format!(
            "\n## [{ts}] `{cat}` — {summary}\n\
             - **Incidente:** `{inc}`\n\
             - **Repositório:** `{repo}`\n\
             - **Detalhes:**\n\
             ```text\n\
             {details}\n\
             ```\n",
            cat = self.category,
            summary = self.summary,
            details = if clean_details.is_empty() {
                "(sem detalhes adicionais)"
            } else {
                clean_details
            }
        )
    }
}

/// Gravador persistente automático de bugs e erros em Markdown (`BUGS_AND_ERRORS.md`) + JSONL (`errors.jsonl`).
#[derive(Clone)]
pub struct ErrorJournal {
    md_path: PathBuf,
    jsonl_path: PathBuf,
    count: Arc<AtomicU64>,
}

impl ErrorJournal {
    pub fn new(base_dir: impl Into<PathBuf>) -> Result<Self> {
        let dir = base_dir.into();
        fs::create_dir_all(&dir)?;

        let md_path = dir.join("BUGS_AND_ERRORS.md");
        let jsonl_path = dir.join("errors.jsonl");
        ensure_markdown_header(&md_path)?;

        let existing = count_existing_entries(&jsonl_path);
        Ok(Self {
            md_path,
            jsonl_path,
            count: Arc::new(AtomicU64::new(existing)),
        })
    }

    pub fn md_path(&self) -> &Path {
        &self.md_path
    }

    pub fn count(&self) -> u64 {
        self.count.load(Ordering::Relaxed)
    }

    /// Anexa automaticamente o erro em `BUGS_AND_ERRORS.md` e `errors.jsonl`.
    pub fn record(&self, entry: &ErrorRecord) -> Result<()> {
        append_markdown_entry(&self.md_path, entry)?;

        if let Ok(json_line) = serde_json::to_string(entry) {
            let mut jf = OpenOptions::new()
                .create(true)
                .append(true)
                .open(&self.jsonl_path)?;
            writeln!(jf, "{json_line}")?;
        }

        self.count.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    /// Espelha opcionalmente o erro em `<repo>/docs/BUGS_AND_ERRORS.md` quando um repositório local existe.
    pub fn mirror_to_repo(&self, repo_root: &Path, entry: &ErrorRecord) -> Result<PathBuf> {
        let docs_dir = repo_root.join("docs");
        fs::create_dir_all(&docs_dir)?;
        let target = docs_dir.join("BUGS_AND_ERRORS.md");
        ensure_markdown_header(&target)?;
        append_markdown_entry(&target, entry)?;
        Ok(target)
    }

    /// Instala um `panic::set_hook` global para gravar qualquer crash inesperado direto no `BUGS_AND_ERRORS.md`.
    pub fn install_panic_hook(md_path: PathBuf) {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let location = info
                .location()
                .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
                .unwrap_or_else(|| "localização desconhecida".into());
            let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
                (*s).to_owned()
            } else if let Some(s) = info.payload().downcast_ref::<String>() {
                s.clone()
            } else {
                "panic sem mensagem textual".into()
            };
            let bt = std::backtrace::Backtrace::capture();
            let rec = ErrorRecord::new(
                "PANIC",
                None,
                None,
                format!("Crash inesperado em {location}"),
                format!("{payload}\n\nBacktrace:\n{bt}"),
            );
            let _ = ensure_markdown_header(&md_path);
            let _ = append_markdown_entry(&md_path, &rec);
            previous(info);
        }));
    }
}

fn ensure_markdown_header(path: &Path) -> Result<()> {
    if !path.exists() {
        fs::write(path, MD_HEADER)?;
    }
    Ok(())
}

fn append_markdown_entry(path: &Path, entry: &ErrorRecord) -> Result<()> {
    let mut f = OpenOptions::new().create(true).append(true).open(path)?;
    f.write_all(entry.to_markdown().as_bytes())?;
    Ok(())
}

fn count_existing_entries(jsonl_path: &Path) -> u64 {
    fs::read_to_string(jsonl_path)
        .map(|s| s.lines().filter(|l| !l.trim().is_empty()).count() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatically_appends_markdown_and_jsonl_entries() {
        let dir = std::env::temp_dir().join(format!(
            "repoguardian-journal-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);

        let journal = ErrorJournal::new(&dir).unwrap();
        let rec = ErrorRecord::new(
            "SANDBOX_FAILURE",
            Some("#1042".into()),
            Some("acme/payments-api".into()),
            "cargo test falhou após 3 tentativas",
            "assertion failed: left == right",
        );
        journal.record(&rec).unwrap();

        assert_eq!(journal.count(), 1);
        let md = fs::read_to_string(journal.md_path()).unwrap();
        assert!(md.contains("SANDBOX_FAILURE"));
        assert!(md.contains("#1042"));
        assert!(md.contains("assertion failed: left == right"));

        let jsonl = fs::read_to_string(dir.join("errors.jsonl")).unwrap();
        assert_eq!(jsonl.lines().count(), 1);

        let _ = fs::remove_dir_all(&dir);
    }
}
