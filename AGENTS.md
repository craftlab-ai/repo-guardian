# AGENTS.md — RepoGuardian

## Resumo
Ecossistema desktop **local-first** de manutenção autônoma de código (**100% Rust**): monitora repositórios via polling ETag (`304`), usa assinaturas locais **BYOS (estilo Orca Dev, sem API key)**, valida correções em `git worktree`/Docker (`--network=none`), abre PRs no GitHub e pausa em um **checkpoint pré-merge** persistido em SQLite WAL antes do merge.

## Stack
- **Linguagem:** 100% Rust (Cargo Workspace com 7 crates em `crates/` — zero Python, zero Node/JS, zero WebView).
- **UI Desktop:** `eframe` / `egui` (GPU nativa, visual **Terminal Preto · 3 Cores**) + `tray-icon` + `notify-rust`.
- **Core / Daemon:** `tokio` (`mpsc`, `watch`, `oneshot`), `reqwest` (`rustls-tls`), `sqlx` (SQLite WAL), `keyring` (cofre nativo do SO).

## Regras Obrigatórias
- **Idioma:** documentação, logs de UI e comunicação com o usuário em Português do Brasil (`pt-BR`); código e identificadores em inglês idiomático.
- **Zero segredos:** nunca gravar tokens, senhas ou chaves em arquivos do repositório ou no SQLite — usar exclusivamente `SecretVault` (`keyring`).
- **Concorrência & Segurança:** nunca segurar `Mutex<SharedState>` durante `.await` de rede/processo; nunca montar URL `sqlite://` com string (usar `SqliteConnectOptions::new().filename`); incluir arquivos `untracked` na avaliação de `RiskPolicy`. Ver detalhes em `.agents/rules/rust-concurrency-and-security.md`.
- **Estética da UI:** manter estritamente **3 cores** (`#000000`, `#F2F2F2`/cinzas neutros, `#E09F1F`), zero neon/gradiente/AI slop, e travar alturas em painéis `egui`. Ver `.agents/rules/ui-terminal-3-colors.md`.
- **Regra de Ouro Pós-Erro:** todo bug encontrado deve ganhar (1) teste de regressão, (2) entrada em `docs/BUGS_AND_ERRORS.md` e (3) guardrail mecânico em `scripts/verify.ps1` quando automatizável.

## Comandos de Verificação (Obrigatórios antes de concluir)
- Verificação completa (guardrails + clippy + testes): `powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\verify.ps1`
- Apenas guardrails rápidos: `powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\verify.ps1 -GuardrailsOnly`
- Rodar app em dev: `cargo run -p guardian-ui`
- Build release Windows: `cargo build --release -p guardian-ui`

## Mapa de Documentos & Harness
- Escopo, fora de escopo e regras de negócio: `PRD.md`
- Progresso atual, próximos passos e decisões: `STATUS.md` *(atualizar a cada entrega relevante)*
- Arquitetura completa: `docs/ARCHITECTURE.md`
- Histórico versionado de bugs/erros: `docs/BUGS_AND_ERRORS.md`
- Regras modulares: `.agents/rules/`
- Skills locais: `.agents/skills/release-windows/SKILL.md` e `.agents/skills/bug-audit-and-journal/SKILL.md`
- Hooks e guardrails mecânicos: `.agents/hooks.json` e `scripts/verify.ps1`
