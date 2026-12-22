---
name: bug-audit-and-journal
description: Protocolo pós-erro (Regra de Ouro da Marlon Harness Forge) para diagnosticar bugs, criar testes de regressão, registrar em docs/BUGS_AND_ERRORS.md e adicionar guardrails mecânicos.
---

# Bug Audit & Journal — RepoGuardian

Ative esta skill sempre que descobrir um bug, receber um relato em `BUGS_AND_ERRORS.md` ou após uma falha em produção/CI.

## Protocolo em 5 Passos
1. **Reproduzir e isolar causa raiz:** inspecione o arquivo exato, o `BUGS_AND_ERRORS.md` (em `%LOCALAPPDATA%\RepoGuardian\BUGS_AND_ERRORS.md`) e os testes existentes.
2. **Escrever teste de regressão:** adicione ao menos 1 teste unitário ou assíncrono que falha sem o fix e passa com ele.
3. **Aplicar correção cirúrgica:** respeite `.agents/rules/rust-concurrency-and-security.md` e `.agents/rules/ui-terminal-3-colors.md`.
4. **Documentar e blindar o harness (Regra de Ouro):**
   - Adicione a entrada resumida em `docs/BUGS_AND_ERRORS.md`.
   - Pergunte: *"isso pode ser barrado automaticamente por código?"* — se sim, adicione um check estático em `scripts/verify.ps1` ou regra em `.agents/rules/`.
   - Atualize `STATUS.md`.
5. **Provar que funciona:** rode `powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\verify.ps1` (exit code 0 obrigatório).
