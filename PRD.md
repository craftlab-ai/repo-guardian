# PRD — RepoGuardian

## Objetivo
Transformar a fila passiva de falhas de CI, vulnerabilidades e débito técnico em um **ciclo fechado e autônomo de manutenção e autocura de repositórios** rodando 100% localmente na máquina do desenvolvedor — com privacidade total, custo zero de API (via assinaturas BYOS) e governança humana antes do merge.

## Escopo Concluído (v0.4.2)
- [x] Workspace **100% Rust** (7 crates: `core`, `storage`, `poller`, `agents`, `sandbox`, `daemon`, `ui`).
- [x] Polling inteligente adaptativo com `ETag` / `If-None-Match` (`304 Not Modified`) e *backoff* exponencial.
- [x] Banco local **SQLite (modo WAL)** com deduplicação por *fingerprint*, auditoria e recuperação pós-reinício.
- [x] Integração **BYOS (estilo Orca Dev)**: detecção automática de CLIs locais (`claude`, `codex`, `gemini`) com lock serial OAuth, suporte a `.cmd`/`.bat` no Windows e fallback offline via `ollama`.
- [x] Sandbox isolado em `git worktree` (local ou Docker `--network=none`) com loop de autocorreção (`max_attempts`) e avaliação de risco incluindo arquivos `untracked`.
- [x] Ciclo de PR GitHub (`open`, `check_pr_health` via Checks API + Status API, `merge`, `close`) e `auto_rebase`.
- [x] **Checkpoint pré-merge** via `tokio::sync::oneshot` + SQLite WAL, com modo **AUTÔNOMO ↔ MANUAL** na mesma janela.
- [x] Interface desktop nativa em **`egui`** (**Terminal Preto · 3 Cores**), cofre nativo `keyring`, bandeja do sistema (`tray-icon`) e notificações nativas (`notify-rust`).
- [x] Registro automático de bugs e erros (`ErrorJournal` em `BUGS_AND_ERRORS.md` + `errors.jsonl` + `std::panic::set_hook`).

## Próximas Evoluções (v0.5.0 Concluído · v0.6+ Backlog)
- [x] Watcher automático pós-PR (`check_pr_health` periódico + `auto_rebase` com `--force-with-lease` quando `mergeable == false`).
- [x] Scanners de segurança locais (`cargo-audit` e `npm audit`) alimentando a fila de incidentes deduplicados.
- [x] Testes end-to-end com servidor HTTP mock local (TCP) cobrindo `SmartPoller` e `GitHubPrClient`.
- [x] Instalador nativo Windows via Inno Setup (`installer/repoguardian.iss`) com opção de auto-start integrado ao CI de release.
- [ ] Suporte a provedores Git adicionais (GitLab / Bitbucket).
- [ ] Revisão automática de comentários de PR via agente BYOS.

## Fora de Escopo (Agora)
- Não é um SDLC completo de criação de produto do zero (concepção, UX, especificação de features novas).
- Não usa Python, Node.js, Electron ou WebView na aplicação desktop.
- Não atua como proxy pago de API keys nem armazena tokens de IA fora dos CLIs BYOS oficiais.

## Regras de Negócio
1. **Checkpoint pré-merge é `ON` por padrão:** alterações só vão para merge sem aprovação humana se o usuário alternar explicitamente a política (`PRÉ-MERGE: AUTO`) **e** o patch for classificado como `RiskLevel::Low`.
2. **Arquivos sensíveis sempre são `RiskLevel::High`:** qualquer toque (inclusive arquivo novo) em `migrations/`, `auth/`, `infra/`, `.github/workflows/` ou `Cargo.toml` exige revisão humana.
3. **Nunca mentir sobre merge remoto:** se houver PR aberto + token GitHub, o incidente só vai para `MERGED` se a API do GitHub confirmar sucesso no merge; em falha, volta para `WAITING_REVIEW` e grava `PR_ERROR`.
4. **Validação determinística manda:** a IA propõe o patch, mas apenas build/lint/testes no sandbox determinam se ele avança para PR.
5. **Segredos só no cofre do SO:** tokens Git vivem exclusivamente no `keyring`; nunca gravar em SQLite, JSONL ou Markdown.
