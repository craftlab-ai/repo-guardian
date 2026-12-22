# RepoGuardian — Registro de Bugs, Erros e Correções

Este arquivo mantém o histórico versionado de bugs conhecidos e corrigidos no projeto. Em tempo de execução, o daemon grava automaticamente novos erros, falhas de sandbox, conflitos de rebase e crashes (`panic`) em `%LOCALAPPDATA%\RepoGuardian\BUGS_AND_ERRORS.md` (com espelhamento estruturado em `errors.jsonl`).

---

## Histórico de Bugs Resolvidos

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
