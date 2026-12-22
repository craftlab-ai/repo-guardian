# RepoGuardian — Registro de Bugs, Erros e Correções

Este arquivo mantém o histórico versionado de bugs conhecidos e corrigidos no projeto. Em tempo de execução, o daemon grava automaticamente novos erros, falhas de sandbox, conflitos de rebase e crashes (`panic`) em `%LOCALAPPDATA%\RepoGuardian\BUGS_AND_ERRORS.md` (com espelhamento estruturado em `errors.jsonl`).

---

## Histórico de Bugs Resolvidos

### [2026-12-22] Auditoria Completa — 9 Bugs Corrigidos (Resolvido em `v0.4.2`)
1. **`CONCURRENCY` — Mutex travado em I/O HTTP (`guardian-daemon`)**: `SmartPoller` e `GitHubPrClient` passaram a implementar `Clone`, sendo clonados fora do `Mutex<SharedState>` antes de qualquer `.await` de rede.
2. **`AUTO_MERGE` — Auto-merge falso sem chamada remota (`guardian-daemon`)**: quando `requires_checkpoint == false` e há PR+token, executa `merge_pull_request` no GitHub; se falhar, cai em `WAITING_REVIEW` + `ErrorJournal`.
3. **`WINDOWS_CLI` — Wrappers `.cmd`/`.bat` do npm falhando em `CreateProcess` (`guardian-agents`)**: `resolve_binary_path` + `build_cli_invocation` detectam `.cmd`/`.bat` (ex.: `claude.cmd`, `codex.cmd`) e executam via `cmd /C`.
4. **`SECURITY_POLICY` — Bypass de risco por arquivos novos não rastreados (`guardian-sandbox`)**: `inspect_diff` agora executa `git add -N .` e lê `git status --porcelain`, impedindo arquivos novos em `migrations/`/`auth/` de passarem como `LOW`.
5. **`POLLER` — Backoff adaptativo ignorado + `PollNow` bloqueante + HTTP 4xx/5xx fora do journal (`guardian-daemon`)**: `PollNow` agora roda em `tokio::spawn`, o ticker respeita `poll_interval_secs`/`last_polled_at` por repo, e respostas `>= 400` gravam `POLL_ERROR` em `BUGS_AND_ERRORS.md`.
6. **`WORKTREE` — Worktrees órfãos e branch `fix/-1042` (`guardian-sandbox`)**: `sanitize_branch_name` gera `fix/1042`, `create_worktree` limpa worktrees anteriores com `prune` + `-B`, e o worktree é removido após o push/diff.
7. **`PR_CHECKS` — `check_pr_health` ignorava GitHub Actions (`guardian-poller`)**: passou a consultar `/commits/{sha}/check-runs` além de `/status`.
8. **`SQLITE_WINDOWS` — Falha em caminhos com espaço/`#`/`%` (`guardian-storage`)**: `Storage::connect_file` trocado de `from_str("sqlite://...")` para `SqliteConnectOptions::new().filename(path)`.
9. **`UI_UX` — Ações pré-merge fora de `WAITING_REVIEW` e remoção de repos (`guardian-ui`)**: botões `[A]`/`[X]` só habilitam em `WAITING_REVIEW` e cada repo ganhou botão `×` (`RemoveRepository`).

### [2026-12-22] `UI_LAYOUT` — Barra superior expandindo 100% da altura da janela no `egui` (Resolvido em `v0.4.0`)
- **Sintoma:** Apenas `REPO-GUARDIAN`, o seletor `AUTÔNOMO | MANUAL` e o texto da direita apareciam; o ciclo de 8 etapas e as 3 colunas eram empurrados para fora da tela.
- **Causa raiz:** `Layout::right_to_left(Align::Center)` chamado diretamente em `cols[2]` dentro de `ui.columns(3)` esticava `TopBottomPanel::top` para toda a altura disponível do viewport.
- **Correção:** Separados `TopBottomPanel::top("top_bar").exact_height(40.0)` e `TopBottomPanel::top("cycle_strip").exact_height(84.0)`, com `allocate_ui_with_layout` de altura fixa em `crates/guardian-ui/src/main.rs`.

---

## Como o Registro Automático Funciona
Sempre que ocorrer qualquer um dos eventos abaixo no app desktop, uma entrada formatada é anexada automaticamente em `BUGS_AND_ERRORS.md`:
- `POLL_ERROR` — falha de rede/API ao consultar GitHub CI via ETag.
- `SANDBOX_FAILURE` — erro ao criar `git worktree` ou rodar validação local/Docker.
- `BYOS_ERROR` — falha ou indisponibilidade em todos os CLIs BYOS + fallback Ollama.
- `PR_ERROR` — erro em `git push`, abertura de PR ou merge remoto no GitHub.
- `VAULT_ERROR` — falha ao gravar credencial no cofre nativo (`keyring`).
- `SHELL_ERROR` — comando executado no console manual finalizado com exit code ≠ 0.
- `PANIC` — crash inesperado capturado automaticamente pelo `std::panic::set_hook` com *backtrace*.
