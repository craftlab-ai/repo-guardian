# RepoGuardian — Plano Definitivo (100% Rust)

Ecossistema desktop **local-first** de manutenção e autocura de repositórios, com integração **BYOS (*Bring Your Own Subscription*, estilo Orca Dev)**, **modo Autônomo + modo Manual** na mesma janela e **checkpoint de revisão humana antes do merge**.

---

## 1. Princípios de Arquitetura
- **100% Rust:** UI nativa, daemon assíncrono, banco embarcado, sandbox Docker e integração Git — sem Python, sem Node/JS, sem WebView obrigatório.
- **Zero API key (BYOS):** reaproveita sessões locais dos CLIs oficiais já autenticados na máquina (`claude`, `codex`, `gemini`, `opencode`) via `portable-pty`/`tokio::process`, com fila serial por conta (evita conflito de *refresh token* OAuth) e fallback opcional para `ollama`.
- **Ciclo de manutenção fechado (não é SDLC de produto):** foca em `observação → triagem → diagnóstico → patch → validação → PR → revisão → merge`.
- **Checkpoint pré-merge persistente:** antes de fazer merge no modo autônomo, o agente grava `WAITING_REVIEW` no SQLite e suspende a task em um `tokio::sync::oneshot::channel<ReviewDecision>`. Se o app fechar, o estado é reconstruído ao reiniciar.

---

## 2. Stack Técnica (Crates)

| Camada | Crates / Tecnologia | Papel |
| :--- | :--- | :--- |
| **UI Desktop** | `iced` (recomendada) ou `egui/eframe` | Renderização nativa em GPU, fonte monoespaçada nítida, `Canvas` para o ciclo em tempo real e zero JS. |
| **Runtime & Eventos** | `tokio` (`sync::broadcast`, `watch`, `oneshot`) | Polling, sandboxes, fila por conta e suspensão/retomada de revisão sem travar a UI. |
| **Polling & Git** | `reqwest` (ETag/`304` + backoff), `octocrab` | Monitora CI, CVEs, SAST, PRs e executa criação de PR, rebase e merge. |
| **Agentes BYOS** | `portable-pty`, `vt100`, trait `AgentProvider` | Roda CLIs autenticados dentro do `git worktree` isolado + fallback `ollama`. |
| **Sandbox & Diff** | `git2` (ou CLI `git`), `bollard` (Docker), `similar`, `syntect` | Cria worktrees isolados, valida build/lint/testes em container restrito e gera diff colorido. |
| **Armazenamento** | `sqlx` (SQLite WAL), `tantivy`, `keyring`, `tracing` | Estado operacional, busca full-text local de código, tokens Git no cofre do SO e logs rotacionados. |
| **Desktop UX** | `tray-icon`, `notify-rust` | Bandeja do sistema e alertas nativos de checkpoint pendente. |

---

## 3. Estrutura do Cargo Workspace

```text
repo-guardian/
├── Cargo.toml
└── crates/
    ├── guardian-ui/        # Terminal Moderno Híbrido (seletor Autônomo/Manual, DAG, diff, PTY)
    ├── guardian-core/      # Máquina de estados, scheduler, políticas de risco e checkpoint oneshot
    ├── guardian-poller/    # ETag/If-None-Match, backoff exponencial, GitHub/GitLab
    ├── guardian-agents/    # Trait AgentProvider + CliSubscription (BYOS) + Ollama fallback
    ├── guardian-sandbox/   # git worktree + bollard/Docker + loop de autocorreção (≤ N tentativas)
    ├── guardian-storage/   # sqlx (SQLite WAL), migrations, tantivy, keyring
    └── guardian-cli/       # Binário opcional para controle rápido no terminal
```

---

## 4. Máquina de Estados & Modos de Operação

```text
[MODO AUTÔNOMO]
OBSERVED ─► TRIAGED ─► DIAGNOSING ─► PATCHING ─► VALIDATING ─► PR_OPENED
                                        ▲            │             │
                                        └─(retry≤N)──┘             ▼
                                                          [WAITING_REVIEW]
                                                        (oneshot + SQLite WAL)
                                                       ┌──────┼──────┐
                                                       ▼      ▼      ▼
                                                    MERGED  REJECTED MANUAL

[MODO MANUAL — na mesma janela]
Seletor visível na barra superior pausa o daemon e transforma o painel central
em editor de diff + console PTY interativo com gatilhos manuais por etapa.
```

---

## 5. Modelo de Dados Mínimo (SQLite WAL)
- `repositories` (`id`, `provider`, `full_name`, `etag`, `poll_interval_s`, `risk_policy`)
- `incidents` (`id`, `repo_id`, `fingerprint`, `title`, `severity`, `state`, `attempts`)
- `agent_accounts` (`id`, `provider`, `label`, `session_path`, `quota_pct`, `locked_by`)
- `patches` (`id`, `incident_id`, `branch`, `diff_path`, `sandbox_exit_code`, `checks_json`)
- `review_checkpoints` (`id`, `incident_id`, `pr_number`, `status`, `decided_at`, `decision`)
- `audit_events` (`id`, `incident_id`, `actor`, `event_type`, `payload_json`, `created_at`)

---

## 6. Fases de Entrega
1. **Fase 1 — Fundação & Poller:** Cargo Workspace + `guardian-storage` (SQLite WAL) + `guardian-poller` (ETag/`304`).
2. **Fase 2 — Motor BYOS & Sandbox:** `guardian-agents` (`claude`/`codex`/`gemini` em PTY) + `guardian-sandbox` (`worktree` + Docker).
3. **Fase 3 — Ciclo Fechado + Checkpoint:** abertura de PR, auto-rebase, `WAITING_REVIEW` com `oneshot` + persistência, auto-merge condicional.
4. **Fase 4 — App Desktop Refinado:** `guardian-ui` em estilo **Terminal Moderno Híbrido Refinado**, alternância **Autônomo / Manual**, bandeja e notificações.
