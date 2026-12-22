param(
    [switch]$GuardrailsOnly
)

$ErrorActionPreference = "Stop"
$failed = @()

function Fail-Check([string]$msg) {
    Write-Host "[FAIL] $msg" -ForegroundColor Red
    $script:failed += $msg
}

function Pass-Check([string]$msg) {
    Write-Host "[PASS] $msg" -ForegroundColor Green
}

Write-Host "=== RepoGuardian Harness Verification ==="

# 1. Tamanho enxuto do AGENTS.md (<= 120 linhas)
if (Test-Path "AGENTS.md") {
    $lines = (Get-Content "AGENTS.md").Count
    if ($lines -gt 120) {
        Fail-Check "AGENTS.md tem $lines linhas (limite do harness: 120; mova detalhes para .agents/rules/)"
    } else {
        Pass-Check "AGENTS.md enxuto ($lines/120 linhas)"
    }
} else {
    Fail-Check "AGENTS.md ausente na raiz"
}

# 2. Presença da memória mínima do harness
foreach ($req in @("PRD.md", "STATUS.md", "docs/BUGS_AND_ERRORS.md", ".agents/hooks.json")) {
    if (-not (Test-Path $req)) {
        Fail-Check "Arquivo obrigatório do harness ausente: $req"
    }
}

$rustFiles = Get-ChildItem -Path "crates" -Recurse -Filter "*.rs"

# 3. Guardrail anti-segredos (tokens reais commitados)
$secretPattern = '(ghp_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}|gho_[A-Za-z0-9]{20,}|sk-[A-Za-z0-9]{24,})'
$secretHits = $rustFiles | Select-String -Pattern $secretPattern
if ($secretHits) {
    Fail-Check "Possível segredo real detectado em código Rust: $($secretHits[0].Path):$($secretHits[0].LineNumber)"
} else {
    Pass-Check "Zero segredos detectados em crates/"
}

# 4. Guardrail SQLite Windows (proíbe URL string sqlite:// em connect_file)
$sqliteUrlHits = $rustFiles | Select-String -Pattern 'format!\(\s*"sqlite://'
if ($sqliteUrlHits) {
    Fail-Check "Uso proibido de format!(\"sqlite://...\") detectado — use SqliteConnectOptions::new().filename()"
} else {
    Pass-Check "SQLite usa SqliteConnectOptions::filename() (seguro no Windows)"
}

# 5. Guardrail Concorrência Tokio (proíbe chamada HTTP direta via lock s.poller. / s.pr_client.)
$lockHttpHits = $rustFiles | Select-String -Pattern 's\.(poller|pr_client)\.(poll_github_ci|open_pull_request|merge_pull_request|close_pull_request|check_pr_health)\('
if ($lockHttpHits) {
    Fail-Check "Chamada HTTP executada segurando Mutex (s.poller/s.pr_client) em $($lockHttpHits[0].Path):$($lockHttpHits[0].LineNumber)"
} else {
    Pass-Check "Zero chamadas HTTP sob Mutex<SharedState>"
}

# 6. Guardrail Layout egui (proíbe right_to_left(Align::Center) direto em cols[N])
$uiFiles = Get-ChildItem -Path "crates/guardian-ui" -Recurse -Filter "*.rs"
$eguiColsHit = $uiFiles | Select-String -Pattern 'cols\[\d+\]\.with_layout\(Layout::right_to_left\(Align::Center\)'
if ($eguiColsHit) {
    Fail-Check "Layout::right_to_left(Align::Center) direto em cols[N] estica o painel no egui ($($eguiColsHit[0].Path):$($eguiColsHit[0].LineNumber))"
} else {
    Pass-Check "Layout egui sem regressão de estiramento vertical"
}

if ($failed.Count -gt 0) {
    Write-Host "`nHarness falhou em $($failed.Count) guardrail(s)." -ForegroundColor Red
    exit 1
}

if ($GuardrailsOnly) {
    Write-Host "`nGuardrails mecânicos OK." -ForegroundColor Green
    exit 0
}

# 7. Clippy estrito + Testes de todo o workspace
Write-Host "`nExecutando cargo clippy --workspace --all-targets -- -D warnings..."
cargo clippy --workspace --all-targets --quiet -- -D warnings
if ($LASTEXITCODE -ne 0) {
    Fail-Check "cargo clippy falhou"
    exit 1
}
Pass-Check "cargo clippy (-D warnings) limpo"

Write-Host "Executando cargo test --workspace..."
cargo test --workspace --quiet
if ($LASTEXITCODE -ne 0) {
    Fail-Check "cargo test falhou"
    exit 1
}
Pass-Check "cargo test --workspace 100% verde"

Write-Host "`n=== VERIFICAÇÃO COMPLETA APROVADA ===" -ForegroundColor Green
exit 0
