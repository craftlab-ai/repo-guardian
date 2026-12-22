# RepoGuardian

**Ecossistema desktop local-first de manutenção autônoma de código — 100% em Rust.**

O RepoGuardian monitora repositórios via polling adaptativo (`ETag` / `304 Not Modified`), utiliza suas assinaturas locais de IA no modelo **BYOS (*Bring Your Own Subscription*, estilo Orca Dev — zero API key)**, valida correções em `git worktree` / Docker (`--network=none`), abre Pull Requests no GitHub e pausa em um **checkpoint pré-merge** persistido em SQLite WAL antes de concluir o merge.

---

## Download (Windows x64)

Baixe o executável nativo standalone (binário único, ~11 MB, sem dependências de Node/Python/WebView):

👉 **[Última Release (`v0.5.0` — Portátil `.exe` + Instalador Windows `setup.exe`)](https://github.com/craftlab-ai/repo-guardian/releases/latest)**

---

## Destaques Técnicos

- **100% Rust:** interface desktop nativa em `egui` (GPU), daemon `tokio`, banco embarcado `sqlx` (SQLite WAL), TLS puro `rustls`, bandeja do sistema (`tray-icon`) e notificações nativas (`notify-rust`).
- **BYOS (Sem API Key):** detecta e orquestra CLIs já autenticados localmente (`claude`, `codex`, `gemini`) com **lock serial por conta OAuth** (previne conflito de *refresh token*) + fallback 100% offline para `ollama`.
- **Autônomo ↔ Manual na mesma janela:** alternância instantânea no topo entre o ciclo autônomo em 8 etapas e o console shell manual real.
- **Checkpoint Pré-Merge Persistente:** suspende o fluxo antes do merge em um `tokio::sync::oneshot` espelhado no SQLite WAL — mesmo fechando o app, o checkpoint sobrevive ao reinício.
- **Cofre Nativo do SO:** o token GitHub fica salvo exclusivamente no Gerenciador de Credenciais do SO (`keyring`), nunca em texto puro no banco.
- **Registro Automático de Bugs e Erros:** todo erro de polling, BYOS, sandbox, PR/merge, console manual ou crash (`panic::set_hook`) é anexado automaticamente em `BUGS_AND_ERRORS.md` + `errors.jsonl` (com espelho em `docs/BUGS_AND_ERRORS.md` no repo local).
- **Watcher Pós-PR & Scanner de Segurança (`v0.5.0`):** monitora saúde de PRs abertos (`check_pr_health`), executa `auto_rebase` + `--force-with-lease` em conflitos (escalando com `REBASE_CONFLICT` se conflitar) e roda `cargo-audit` / `npm audit` criando incidentes deduplicados automaticamente.

---

## Estrutura do Workspace

```text
repo-guardian/
├── .github/workflows/ci.yml      # Clippy (-D warnings), testes e build release
├── crates/
│   ├── guardian-core/            # Máquina de estados, RiskPolicy e CheckpointBroker (oneshot)
│   ├── guardian-storage/         # SQLite WAL (sqlx), auditoria e cofre nativo (keyring)
│   ├── guardian-poller/          # Poller ETag/304 + GitHubPrClient (abrir/check/merge/fechar)
│   ├── guardian-agents/          # ProviderOrchestrator BYOS (claude/codex/gemini) + Ollama
│   ├── guardian-sandbox/         # git worktree + Docker (--network=none) + auto_rebase
│   ├── guardian-daemon/          # Daemon Tokio com canais watch/mpsc e console manual
│   └── guardian-ui/              # App desktop egui (Terminal Preto · 3 Cores) + tray/toast
├── docs/
│   ├── ARCHITECTURE.md           # Plano arquitetural completo
│   ├── BUGS_AND_ERRORS.md        # Histórico versionado de bugs/erros
│   └── ui-concepts/              # Protótipos HTML de exploração visual
├── Cargo.toml
└── LICENSE
```

---

## Compilar a partir do Código-Fonte

```powershell
# Validar clippy estrito e rodar todos os testes
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# Executar em modo dev
cargo run -p guardian-ui

# Gerar executável otimizado (LTO thin + strip)
cargo build --release -p guardian-ui
# Saída: target\release\guardian-ui.exe
```

---

## Atalhos de Teclado

| Tecla | Ação |
| :--- | :--- |
| `M` | Alternar entre **AUTÔNOMO** e **MANUAL** |
| `A` / `X` | **Aprovar e Merge** / **Rejeitar Patch** no checkpoint pré-merge |
| `R` | Abrir modal **Remediar Local** (worktree + validação local ou Docker) |
| `S` | Executar **Scanner de Segurança** local (`cargo-audit` / `npm audit`) |
| `L` | Alternar painel inferior entre **Logs/Console** e **Auditoria SQLite** |
| `B` | Abrir **`BUGS_AND_ERRORS.md`** (registro automático de erros e crashes) |
| `P` | Disparar polling ETag imediato |
| `Ctrl+K` | Abrir **Cofre Git** (`keyring` nativo do SO) |
| `Space` | Pausar / retomar daemon (*kill switch*) |
| `J` / `K` | Navegar na fila de incidentes |

---

## Licença

[MIT](LICENSE) — CraftLab AI.
