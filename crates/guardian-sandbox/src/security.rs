use anyhow::{bail, Result};
use chrono::Utc;
use guardian_core::{Incident, IncidentState, RiskLevel, Severity};
use serde_json::Value;
use std::path::Path;
use tokio::process::Command;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecurityFinding {
    pub tool: String,
    pub advisory_id: String,
    pub package: String,
    pub title: String,
    pub severity: Severity,
}

impl SecurityFinding {
    pub fn into_incident(self, repo_id: &str, repo_name: &str, max_attempts: u32) -> Incident {
        let now = Utc::now();
        let norm = format!("{}:{}:{}", self.tool, self.advisory_id, self.package);
        let id = format!(
            "SEC-{}",
            uuid::Uuid::new_v4().to_string()[..6].to_uppercase()
        );
        Incident {
            id,
            repo_id: repo_id.to_owned(),
            repo_name: repo_name.to_owned(),
            fingerprint: Incident::compute_fingerprint(repo_name, "security-scan", &norm),
            title: format!("[{}] {} ({})", self.advisory_id, self.title, self.package),
            source: self.tool,
            severity: self.severity,
            risk: match self.severity {
                Severity::Critical | Severity::High => RiskLevel::High,
                _ => RiskLevel::Medium,
            },
            state: IncidentState::Observed,
            attempts: 0,
            max_attempts,
            pr_number: None,
            branch: None,
            assigned_account: None,
            root_cause: Some(format!(
                "Vulnerabilidade {} detectada no pacote {}",
                self.advisory_id, self.package
            )),
            diff_preview: None,
            created_at: now,
            updated_at: now,
        }
    }
}

/// Faz parse do JSON gerado por `cargo audit --json`.
pub fn parse_cargo_audit_json(raw: &str) -> Result<Vec<SecurityFinding>> {
    let val: Value = serde_json::from_str(raw)?;
    let list = val
        .get("vulnerabilities")
        .and_then(|v| v.get("list"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    let mut findings = Vec::new();
    for item in list {
        let Some(adv) = item.get("advisory") else {
            continue;
        };
        let advisory_id = adv
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("RUSTSEC-UNKNOWN")
            .to_owned();
        let package = adv
            .get("package")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_owned();
        let title = adv
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("Vulnerabilidade em crate Rust")
            .to_owned();
        let severity = match adv.get("cvss").and_then(Value::as_str) {
            Some(c) if c.contains("C:H") || c.contains("A:H") => Severity::Critical,
            Some(_) => Severity::High,
            None => Severity::High,
        };
        findings.push(SecurityFinding {
            tool: "cargo-audit".into(),
            advisory_id,
            package,
            title,
            severity,
        });
    }
    Ok(findings)
}

/// Faz parse do JSON gerado por `npm audit --json` (npm v7+).
pub fn parse_npm_audit_json(raw: &str) -> Result<Vec<SecurityFinding>> {
    let val: Value = serde_json::from_str(raw)?;
    let Some(vulns) = val.get("vulnerabilities").and_then(Value::as_object) else {
        return Ok(Vec::new());
    };

    let mut findings = Vec::new();
    for (pkg, info) in vulns {
        let sev_str = info.get("severity").and_then(Value::as_str).unwrap_or("moderate");
        let severity = match sev_str {
            "critical" => Severity::Critical,
            "high" => Severity::High,
            "moderate" => Severity::Medium,
            _ => Severity::Low,
        };

        let (advisory_id, title) = info
            .get("via")
            .and_then(Value::as_array)
            .and_then(|arr| arr.iter().find(|v| v.is_object()))
            .map(|obj| {
                let id = obj
                    .get("source")
                    .and_then(Value::as_u64)
                    .map(|n| format!("GHSA-{n}"))
                    .unwrap_or_else(|| format!("NPM-{pkg}"));
                let t = obj
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or("Vulnerabilidade npm")
                    .to_owned();
                (id, t)
            })
            .unwrap_or_else(|| (format!("NPM-{pkg}"), format!("Dependência vulnerável: {pkg}")));

        findings.push(SecurityFinding {
            tool: "npm-audit".into(),
            advisory_id,
            package: pkg.clone(),
            title,
            severity,
        });
    }
    Ok(findings)
}

/// Executa scanners de segurança locais (`cargo-audit` e/ou `npm audit`) conforme lockfiles no repo.
pub async fn scan_local_security(repo_root: &Path) -> Result<Vec<SecurityFinding>> {
    let mut findings = Vec::new();
    let mut ran_any = false;

    if repo_root.join("Cargo.lock").exists() {
        ran_any = true;
        let out = Command::new("cargo")
            .current_dir(repo_root)
            .args(["audit", "--json"])
            .output()
            .await;

        match out {
            Ok(o) => {
                let stdout = String::from_utf8_lossy(&o.stdout);
                if stdout.trim_start().starts_with('{') {
                    findings.extend(parse_cargo_audit_json(&stdout)?);
                } else if !o.status.success() {
                    let stderr = String::from_utf8_lossy(&o.stderr);
                    bail!(
                        "cargo-audit indisponível ou falhou (instale com `cargo install cargo-audit`): {}",
                        stderr.trim()
                    );
                }
            }
            Err(e) => bail!("falha ao invocar cargo audit: {e}"),
        }
    }

    if repo_root.join("package-lock.json").exists() {
        ran_any = true;
        let out = if cfg!(windows) {
            Command::new("cmd")
                .current_dir(repo_root)
                .args(["/C", "npm", "audit", "--json"])
                .output()
                .await
        } else {
            Command::new("npm")
                .current_dir(repo_root)
                .args(["audit", "--json"])
                .output()
                .await
        };

        if let Ok(o) = out {
            let stdout = String::from_utf8_lossy(&o.stdout);
            if stdout.trim_start().starts_with('{') {
                findings.extend(parse_npm_audit_json(&stdout)?);
            }
        }
    }

    if !ran_any {
        bail!(
            "nenhum Cargo.lock ou package-lock.json encontrado em {}",
            repo_root.display()
        );
    }

    Ok(findings)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cargo_audit_vulnerabilities_into_incidents() {
        let sample = r#"{
            "vulnerabilities": {
                "found": true,
                "list": [
                    {
                        "advisory": {
                            "id": "RUSTSEC-2026-0042",
                            "package": "openssl",
                            "title": "Buffer overflow in TLS parser",
                            "cvss": "CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H"
                        }
                    }
                ]
            }
        }"#;

        let findings = parse_cargo_audit_json(sample).unwrap();
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].advisory_id, "RUSTSEC-2026-0042");
        assert_eq!(findings[0].severity, Severity::Critical);

        let inc = findings[0].clone().into_incident("r1", "acme/app", 3);
        assert!(inc.id.starts_with("SEC-"));
        assert_eq!(inc.risk, RiskLevel::High);
        assert!(inc.title.contains("RUSTSEC-2026-0042"));
    }

    #[test]
    fn parses_npm_audit_vulnerabilities() {
        let sample = r#"{
            "vulnerabilities": {
                "lodash": {
                    "severity": "high",
                    "via": [
                        { "source": 109876, "title": "Prototype Pollution in lodash" }
                    ]
                }
            }
        }"#;

        let findings = parse_npm_audit_json(sample).unwrap();
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].package, "lodash");
        assert_eq!(findings[0].advisory_id, "GHSA-109876");
        assert_eq!(findings[0].severity, Severity::High);
    }
}
