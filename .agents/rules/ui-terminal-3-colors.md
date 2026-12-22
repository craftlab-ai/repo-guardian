# Regras da Interface Desktop (`guardian-ui` · `egui`)

## 1. Paleta Estrita de 3 Cores (Anti-AI-Slop)
- **Cor 1 — Preto Puro:** `#000000` (canvas), `#080808` (painéis), `#101010` (seleção), `#1E1E1E` (bordas cirúrgicas `1px`).
- **Cor 2 — Branco & Cinza Neutro:** `#F2F2F2` (principal), `#9A9A9A` (secundário), `#585858` (metadados). Zero tons azulados.
- **Cor 3 — Destaque Único:** `#E09F1F` (âmbar seco) reservado **apenas** ao modo ativo, estágio de revisão pré-merge, alertas e ação primária `[A] APROVAR E MERGE`.
- **Proibido:** gradientes, sombras, brilhos neon, badges coloridos, roxo/ciano/magenta/verde-neon, cantos arredondados estilo SaaS (`Rounding::ZERO` sempre).

## 2. Layout `egui` (Prevenção de Regressão v0.4.0)
- **Nunca usar `Layout::right_to_left(Align::Center)` diretamente dentro de `ui.columns(...)`:** colunas em `egui` herdam toda a altura do viewport e expandem `TopBottomPanel` para 100% da tela.
- **Alturas travadas nos painéis superiores/inferiores:**
  - `top_bar`: `.exact_height(40.0)` com `allocate_ui_with_layout` de altura fixa.
  - `cycle_strip`: `.exact_height(84.0)` com células `allocate_ui(Vec2::new(cell_w, 56.0))`.
  - `bottom_keys`: `.exact_height(28.0)`.
- **Literais `f32` explícitos em `Stroke::new`:** sempre usar `1.0_f32` / `0.5_f32` para evitar lint `float_literal_f32_fallback` do Rust 1.100+.

## 3. Regras de Interação
- Botões e atalhos `[A] APROVAR` e `[X] REJEITAR` só devem ficar ativos quando `incident.state == IncidentState::WaitingReview`.
- Seletor **`AUTÔNOMO | MANUAL`** sempre visível no centro da barra superior.
- Todo incidente/repo pode ser gerenciado sem abrir arquivos externos (`+ADD`, `×`, `[CTRL+K] COFRE`, `[R] REMEDIAR`, `[B] BUGS.MD`, `[L] AUDITORIA`).
