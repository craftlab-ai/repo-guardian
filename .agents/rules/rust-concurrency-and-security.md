# Regras de Concorrência, Segurança e Windows (Rust)

Regras mecânicas e arquiteturais originadas da auditoria de produção (`v0.4.2`). Todas devem ser respeitadas em qualquer PR.

## 1. Concorrência Tokio
- **Proibido segurar `Mutex<SharedState>` em `.await` de I/O externo:** sempre clone `SmartPoller`, `GitHubPrClient` ou `Arc<ProviderOrchestrator>` dentro de um bloco curto de lock, solte o guarda e só então faça `.await`.
- **Comandos de longa duração sempre em `tokio::spawn`:** `PollNow`, `RemediateIncident` e `RunManualCommand` nunca devem bloquear o loop principal `while let Some(cmd) = cmd_rx.recv().await`.
- **Sem recursão assíncrona em waiters:** `spawn_review_waiter` usa `loop` explícito até `apply_review_decision` retornar `true`.
- **Lock serial por conta OAuth BYOS:** cada `CliSubscriptionProvider` mantém seu próprio `Arc<Mutex<()>>` para evitar conflitos de rotação de *refresh token*.

## 2. Segurança & Política de Risco
- **Arquivos `untracked` obrigatórios no diff:** `WorktreeSandbox::inspect_diff` deve sempre rodar `git add -N .` e complementar com `git status --porcelain` antes de chamar `RiskPolicy::evaluate_patch`.
- **Auto-merge nunca mente:** quando `!requires_checkpoint`, se houver `token` + `pr_number`, a chamada `merge_pull_request` deve ter sucesso antes de gravar `IncidentState::Merged`; qualquer erro reverte para `WaitingReview` e grava `PR_ERROR`.
- **Isolamento de sandbox:** containers Docker devem sempre usar `--network=none`, `--memory=2g` e `--cpus=2`.
- **Cofre nativo obrigatório:** segredos Git entram apenas via `SecretVault` (`keyring`); nunca em SQLite, JSONL, `.env` commitado ou logs.

## 3. Compatibilidade Windows
- **SQLite sem string URL:** sempre abrir arquivos com `SqliteConnectOptions::new().filename(path)` (nunca `format!("sqlite://{path}")`) para suportar espaços, `#` e `%` em `C:\Users\...`.
- **CLIs npm (`.cmd`/`.bat`):** resolver caminho completo via `resolve_binary_path` e invocar `.cmd`/`.bat` via `cmd /C` (`build_cli_invocation`).
- **Limpeza de worktree:** sempre sanitizar nome de branch com `sanitize_branch_name`, fazer `git worktree prune` + `-B` na criação e remover o worktree após push/diff.
