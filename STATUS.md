# STATUS — RepoGuardian

## Estado Atual
- **Versão publicada:** `v0.4.2` ([craftlab-ai/repo-guardian](https://github.com/craftlab-ai/repo-guardian))
- **Qualidade:** `cargo clippy --workspace --all-targets -- -D warnings` (0 avisos) · **20/20 testes** passando · executável Windows `11,48 MB`.

## Feito
- [x] **Fase 0:** Arquitetura definitiva (`docs/ARCHITECTURE.md`) + 6 explorações visuais (`docs/ui-concepts/`), fechado no visual **06 · Terminal Preto (3 Cores)**.
- [x] **Fase 1:** Cargo Workspace 100% Rust, máquina de estados, `RiskPolicy`, `CheckpointBroker` (`oneshot`), SQLite WAL, cofre `keyring` e poller ETag.
- [x] **Fase 2:** Motor BYOS (`claude`/`codex`/`gemini`) + fallback `ollama`, `WorktreeSandbox` (local/Docker `--network=none`), `guardian-daemon` (Tokio `watch`/`mpsc`) e UI `egui` conectada + console manual real.
- [x] **Fase 3:** `GitHubPrClient` (abrir/check/merge/fechar), `commit_and_push`, `auto_rebase` e modal `[CTRL+K] COFRE`.
- [x] **Fase 4 (`v0.4.0`):** Bandeja do sistema (`tray-icon`), notificações nativas (`notify-rust`), modal `[R] REMEDIAR`, aba `[L] AUDITORIA SQLITE`, fix de layout da barra superior `egui`, publicação na org `craftlab-ai` + CI GitHub Actions.
- [x] **v0.4.1:** `ErrorJournal` automático (`BUGS_AND_ERRORS.md` + `errors.jsonl` + espelho em repo local), `std::panic::set_hook`, atalho `[B] BUGS.MD` e templates de issue GitHub.
- [x] **v0.4.2:** Auditoria profunda com correção dos **9 bugs** (concorrência sem lock em HTTP, auto-merge remoto real, wrappers `.cmd` no Windows, bypass `untracked` em `RiskPolicy`, backoff adaptativo + `PollNow` assíncrono, sanitização/limpeza de worktree, Checks API do GitHub Actions, `SqliteConnectOptions::new().filename`, UX de botões pré-merge + remoção de repos).
- [x] **Harness Completo (Marlon Harness Forge):** `AGENTS.md`, `PRD.md`, `STATUS.md`, `.agents/rules/`, `.agents/skills/`, `.agents/hooks.json` e `scripts/verify.ps1`.

## Próximos Passos (v0.5.0)
- [ ] Implementar watcher automático pós-PR (`check_pr_health` periódico + `auto_rebase` quando `mergeable == false`).
- [ ] Integrar scanner de segurança local (`cargo-audit` / vulnerabilidades) criando incidentes automaticamente.
- [ ] Adicionar testes end-to-end com servidor HTTP mock local (`wiremock`/TCP) validando fluxo completo de `SmartPoller` e `GitHubPrClient`.
- [ ] Gerar instalador Windows (`.msi` / Inno Setup) no workflow de release.

## Decisões Tomadas
- **2026-12-22:** Adotar **100% Rust** sem Python/Node/WebView e interface nativa em **`egui`** (descartado `iced` por escolha do Marlon).
- **2026-12-22:** Adotar modelo **BYOS (estilo Orca Dev)** — zero API keys; orquestração dos CLIs autenticados localmente com lock serial por conta OAuth + fallback `ollama`.
- **2026-12-22:** Estética travada em **Terminal Preto · 3 Cores** (`#000000`, `#F2F2F2`/cinzas neutros, `#E09F1F`) — rejeitada qualquer estética neon/colorida com cara de IA.
- **2026-12-22:** Modo **AUTÔNOMO** e **MANUAL** convivendo na mesma janela com seletor fixo no topo + **checkpoint pré-merge** persistido em SQLite WAL + `tokio::sync::oneshot`.
- **2026-12-22:** Registro automático de todos os erros e `panic`s em `BUGS_AND_ERRORS.md` + `errors.jsonl`.
- **2026-12-22:** Repositório oficial hospedado em `https://github.com/craftlab-ai/repo-guardian` (público, licença MIT, binários anexados nas Releases).
