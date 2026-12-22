---
name: release-windows
description: Procedimento oficial para empacotar, validar e publicar uma nova release Windows do RepoGuardian em craftlab-ai/repo-guardian.
---

# Release Windows — RepoGuardian

Use esta skill sempre que for publicar uma nova versão (`vX.Y.Z`) do RepoGuardian no GitHub.

## Passos Obrigatórios
1. **Atualizar versão & documentação:**
   - Atualizar o rótulo de versão em `crates/guardian-ui/src/main.rs` (`X.Y.Z-rs`).
   - Atualizar link da release em `README.md` e registrar a entrega em `STATUS.md`.
2. **Validar via harness mecânico (obrigatório antes de taggear):**
   ```powershell
   powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\verify.ps1
   ```
3. **Compilar binário release (fechando instância aberta antes, se houver):**
   ```powershell
   Stop-Process -Name guardian-ui -Force -ErrorAction SilentlyContinue
   cargo build --release -p guardian-ui
   ```
4. **Empacotar executável + checksum SHA256:**
   ```powershell
   $ver = "vX.Y.Z"
   $dist = "target\release\dist"
   New-Item -ItemType Directory -Force $dist | Out-Null
   $exe = "$dist\repoguardian-$ver-windows-x86_64.exe"
   Copy-Item -Force "target\release\guardian-ui.exe" $exe
   $hash = (Get-FileHash $exe -Algorithm SHA256).Hash.ToLower()
   "$hash  repoguardian-$ver-windows-x86_64.exe" | Out-File -Encoding ascii "$dist\SHA256SUMS.txt"
   ```
5. **Commit, tag e publicação no GitHub:**
   ```powershell
   git add -A
   git commit -m "release: RepoGuardian $ver"
   git push origin main
   git tag -a $ver -m "RepoGuardian $ver"
   git push origin $ver
   gh release create $ver $exe "$dist\SHA256SUMS.txt" --repo craftlab-ai/repo-guardian --title "RepoGuardian $ver" --notes "<changelog>"
   ```
