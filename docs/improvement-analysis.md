# Analyse architecturale et axes d'amélioration — minter

> Document technique — analyse de la codebase minter v2.2.0
> Date : 2026-04-09
>
> Complément produit : [Analyse fonctionnelle et conceptuelle](product-improvement-analysis.md)

## Table des matières

1. [Vue d'ensemble](#1-vue-densemble)
2. [Axe 1 : Modularisation du code](#axe-1--modularisation-du-code)
3. [Axe 2 : Factorisation des parseurs](#axe-2--factorisation-des-parseurs)
4. [Axe 3 : Pipeline CI/CD frontend](#axe-3--pipeline-cicd-frontend)
5. [Axe 4 : Gestion d'erreurs unifiée](#axe-4--gestion-derreurs-unifiée)
6. [Axe 5 : Tests property-based pour les parseurs](#axe-5--tests-property-based-pour-les-parseurs)
7. [Axe 6 : Observabilité et télémétrie](#axe-6--observabilité-et-télémétrie)
8. [Axe 7 : Sécurité de la chaîne d'approvisionnement](#axe-7--sécurité-de-la-chaîne-dapprovisionnement)
9. [Axe 8 : Documentation architecture (ADR)](#axe-8--documentation-architecture-adr)
10. [Axe 9 : Extension des outils MCP](#axe-9--extension-des-outils-mcp)
11. [Axe 10 : Performance et benchmarks](#axe-10--performance-et-benchmarks)
12. [Synthèse et priorisation](#synthèse-et-priorisation)

---

## 1. Vue d'ensemble

### Stack technique

| Composant | Technologi | Taille approximative |
|-----------|-----------|---------------------|
| CLI Rust | Rust 2024, clap, tokio, axum | ~17 000 lignes |
| Serveur MCP | rmcp 0.16 | ~2 000 lignes |
| Frontend web | React 19, TypeScript, Vite, Tailwind | ~4 000 lignes |
| Tests | assert_cmd, vitest, criterion | ~5 000 lignes |
| Docs | Markdown | 15+ fichiers |

### Architecture actuelle

```
minter (CLI)
├── src/main.rs          → Point d'entrée clap
├── src/core/
│   ├── parser/          → Parseurs DSL .spec et .nfr (manuel)
│   ├── validation/      → Validation sémantique + cross-références
│   ├── graph/           → Graphe de dépendances + cache SHA-256
│   ├── commands/        → Implémentation des commandes CLI
│   ├── web/             → Serveur axum + WebSocket + état UI
│   ├── content.rs       → Textes embarqués (grammar, guides) — 1182 lignes
│   ├── config.rs        → Configuration projet
│   └── discover.rs      → Découverte de fichiers
├── src/mcp/             → Serveur MCP (tools: validate, inspect, graph...)
├── src/model.rs         → Modèles de données (Spec, Behavior, NfrSpec)
└── web/                 → Frontend React (build embarqué via rust-embed)
```

### Points forts constatés

- Parseurs DSL écrits à la main, sans dépendance externe — bon contrôle
- Cache de graphe par hash de contenu (SHA-256) — validation incrémentale efficace
- Benchmarks criterion pour mesurer la latence de validation
- Tests d'intégration complets avec `assert_cmd`
- Documentation riche et structurée (15+ fichiers dans `docs/`)
- Serveur MCP fonctionnel avec 10+ outils exposés
- Dashboard web temps réel via WebSocket

---

## Axe 1 : Modularisation du code

### Constat

Trois fichiers dépassent largement la taille recommandée (500-800 lignes) :

| Fichier | Lignes | Problème |
|---------|--------|----------|
| `src/core/web/state.rs` | 1 829 | God object — gère état UI, validation, actions, lock |
| `src/core/content.rs` | 1 182 | Textes embarqués mélangés avec tests unitaires |
| `src/mcp/tools/mod.rs` | 1 032 | Trop de tools dans un seul module |
| `src/core/parser/fr.test.rs` | 1 484 | Tests inline dans le source |
| `src/core/parser/nfr.test.rs` | 872 | Tests inline dans le source |
| `src/core/commands/coverage.rs` | 1 018 | Commande monolithique |

### Recommandations

#### 1.1 Séparer les textes embarqués

`content.rs` contient à la fois les textes statiques (grammar, guides) et les tests unitaires qui vérifient leur contenu. Séparer en :

```
src/core/content/
├── mod.rs           → Ré-exports
├── grammar.rs       → fr_grammar(), nfr_grammar()
├── scaffolds.rs     → fr_scaffold(), nfr_scaffold()
├── guides/          → Un module par guide
│   ├── mod.rs
│   ├── workflow.rs
│   ├── authoring.rs
│   ├── smells.rs
│   ├── nfr.rs
│   └── ...
└── tests.rs         → Tests unitaires centralisés
```

Ou.externaliser les textes en fichiers `.md` embarqués via `include_str!` :

```
src/core/content/
├── grammar/fr.md
├── grammar/nfr.md
├── guides/workflow.md
├── guides/authoring.md
└── ...
```

Bénéfice : les textes sont modifiables sans recompiler le code Rust, les tests peuvent cibler des fichiers spécifiques.

#### 1.2 Décomposer `web/state.rs`

Le `UiState` (1829 lignes) fait trop de choses. Le décomposer en :

```
src/core/web/state/
├── mod.rs           → UiState (agrégat)
├── project.rs       → Chargement/découverte des specs
├── validation.rs    → Validation et statuts
├── coverage.rs      → Index de couverture
├── lock.rs          → Gestion du lock file
├── actions.rs       → Exécution des actions (regenerate_lock, etc.)
└── types.rs         → Types sérialisables (SpecInfo, NfrInfo, etc.)
```

#### 1.3 Répartir les tests inline

Déplacer `fr.test.rs` et `nfr.test.rs` vers `tests/parser_fr.rs` et `tests/parser_nfr.rs` (tests d'intégration) ou garder des tests unitaires mais dans des fichiers séparés :

```
src/core/parser/
├── fr.rs
├── fr_tests.rs      → ou tests/fr_parser.rs
├── nfr.rs
└── nfr_tests.rs
```

### Priorité : **Haute** — impact direct sur la maintenabilité

---

## Axe 2 : Factorisation des parseurs

### Constat

Les parseurs `fr.rs` (756 lignes) et `nfr.rs` (570 lignes) partagent une infrastructure de navigation quasi identique :

```rust
// Dupliqué dans les deux parseurs :
struct Parser<'a> { lines: Vec<&'a str>, pos: usize }
fn line_num(&self) -> usize
fn at_end(&self) -> bool
fn current_line(&self) -> &'a str
fn advance(&mut self)
fn skip_blank_lines(&mut self)
fn err(&self, msg: impl Into<String>) -> Vec<ParseError>
```

Aussi dans `parser/common.rs` : `first_word`, `parse_quoted_string`, `unquote`.

### Recommandation

Créer une couche d'abstraction commune :

```rust
// src/core/parser/reader.rs
pub struct LineReader<'a> {
    lines: Vec<&'a str>,
    pos: usize,
}

impl<'a> LineReader<'a> {
    pub fn new(source: &'a str) -> Self;
    pub fn line_num(&self) -> usize;
    pub fn at_end(&self) -> bool;
    pub fn current_line(&self) -> &'a str;
    pub fn advance(&mut self);
    pub fn skip_blank_lines(&mut self);
    pub fn skip_comments(&mut self);
    pub fn error(&self, msg: impl Into<String>) -> ParseError;
}
```

Les parseurs `fr.rs` et `nfr.rs` utiliseraient `LineReader` au lieu de leur propre implémentation.

### Bénéfice

- Réduction d'environ 150 lignes dupliquées
- Comportement de navigation consistent entre les deux DSL
- Plus facile d'ajouter des fonctionnalités (ex: support multi-lignes)

### Priorité : **Moyenne** — refactoring sans changement de comportement

---

## Axe 3 : Pipeline CI/CD frontend

### Constat

Le frontend web (`web/`) n'est **pas testé ni buildé en CI**. Les assets buildés sont commités manuellement dans `src/core/web/assets/`.

Le workflow CI (`.github/workflows/ci.yml`) ne fait que :
- `cargo fmt --check`
- `cargo clippy -- -D warnings`
- `cargo test --all-targets`
- `cargo run -- ci` (intégrité des specs)
- Benchmarks (continue-on-error)
- Commitlint

### Problèmes

1. **Pas de build frontend en CI** — un développeur peut committer du code TS cassé
2. **Assets commités manuellement** — risque de désynchronisation entre `web/src/` et `src/core/web/assets/`
3. **Pas de tests frontend en CI** — les tests vitest ne sont jamais exécutés automatiquement
4. **Pas de lint frontend en CI** — eslint n'est pas exécuté

### Recommandation

Ajouter un job frontend dans `.github/workflows/ci.yml` :

```yaml
frontend:
  name: Frontend (${{ matrix.os }})
  runs-on: ${{ matrix.os }}
  strategy:
    matrix:
      os: [ubuntu-latest]
  steps:
    - uses: actions/checkout@v5
    - uses: actions/setup-node@v5
      with:
        node-version: 24
        cache: npm
        cache-dependency-path: web/package-lock.json
    - run: npm ci
      working-directory: web
    - run: npm run lint
      working-directory: web
    - run: npm run test
      working-directory: web
    - run: npm run build
      working-directory: web
    - name: Check assets in sync
      run: |
        # Vérifier que les assets buildés correspondent au source
        diff -r web/dist/ src/core/web/assets/ --exclude="*.woff2" || exit 1
```

Ou automatiser le build des assets via un script :

```bash
# scripts/build-web-assets.sh
#!/bin/bash
cd web && npm ci && npm run build
rm -rf ../src/core/web/assets/assets
cp -r dist/assets ../src/core/web/assets/
cp dist/index.html ../src/core/web/assets/
cp dist/*.svg ../src/core/web/assets/ 2>/dev/null || true
```

### Priorité : **Haute** — qualité et fiabilité

---

## Axe 4 : Gestion d'erreurs unifiée

### Constat

L gestion des erreurs est inconsistante :

- Certaines fonctions retournent `Result<T, E>`
- D'autres appellent `process::exit(1)` directement
- `main.rs` a un pattern `load_config_or_exit()` répété 6+ fois
- Le code MCP utilise `ErrorData` de rmcp
- Le code web utilise des codes de statut HTTP

Exemple de duplication dans `main.rs` :

```rust
// Répété pour validate, coverage, graph, lock :
let config = load_config_or_exit();
if let Err(e) = minter::core::config::require_specs(&config) {
    eprintln!("error: {}", e);
    process::exit(1);
}
```

### Recommandation

Introduire un type d'erreur centralisé :

```rust
// src/error.rs
pub enum MinterError {
    Io(std::io::Error),
    Parse(Vec<ParseError>),
    Validation(Vec<SemanticError>),
    Config(String),
    NotFound(String),
    // ...
}

impl MinterError {
    pub fn exit_code(&self) -> i32 { /* mapping */ }
    pub fn message(&self) -> String { /* formatage */ }
}

pub type Result<T> = std::result::Result<T, MinterError>;
```

Et dans `main.rs`, un wrapper unique :

```rust
fn run() -> Result<i32> { /* toutes les commandes */ }

fn main() {
    let code = match run() {
        Ok(code) => code,
        Err(e) => {
            eprintln!("error: {}", e.message());
            e.exit_code()
        }
    };
    process::exit(code);
}
```

### Priorité : **Moyenne** — améliore la robustesse

---

## Axe 5 : Tests property-based pour les parseurs

### Constat

Les parseurs sont testés avec des cas unitaires écrits à la main (`fr.test.rs` : 1484 lignes, `nfr.test.rs` : 872 lignes). Il n'y a pas de tests property-based pour détecter des cas limites.

### Recommandation

Ajouter `proptest` comme dev-dependency et écrire des propriétés :

```rust
// tests/parser_properties.rs
use proptest::prelude::*;

proptest! {
    #[test]
    fn parse_never_panics(ref s in "[\x20-\x7E\n]{0,2000}") {
        let _ = minter::core::parser::fr::parse(s);
        let _ = minter::core::parser::nfr::parse_nfr(s);
    }

    #[test]
    fn parse_roundtrip(spec in valid_spec_strategy()) {
        let parsed = minter::core::parser::fr::parse(&spec).unwrap();
        // Vérifier que le parsing est déterministe
        let parsed2 = minter::core::parser::fr::parse(&spec).unwrap();
        assert_eq!(parsed, parsed2);
    }
}
```

### Bénéfice

- Détection automatique de cas limites (entrées malformées, Unicode, etc.)
- Confiance accrue dans la robustesse des parseurs

### Priorité : **Moyenne**

---

## Axe 6 : Observabilité et télémétrie

### Constat

Aucune télémétrie, pas de logs structurés, pas de métriques. Le tool utilise `eprintln!` pour les warnings.

### Recommandation

Introduire `tracing` pour des logs structurés :

```rust
// src/lib.rs
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};

pub fn init_logging(level: tracing::Level) {
    tracing_subscriber::registry()
        .with(tracing_subscriber::EnvFilter::from_default_env())
        .with(tracing_subscriber::fmt::layer())
        .init();
}
```

Ajouter des spans pour les opérations clés :

```rust
#[tracing::instrument]
pub fn validate_file(path: &Path) -> Result<ValidationResult> {
    let span = tracing::info_span!("validate_file", path = %path.display());
    // ...
}
```

Optionnellement, ajouter une flag `--metrics` qui expose des métriques Prometheus sur le dashboard web.

### Priorité : **Basse** — nice to have

---

## Axe 7 : Sécurité de la chaîne d'approvisionnement

### Constat

- Pas de Dependabot configuré
- Pas de CodeQL
- Pas de scan de vulnérabilités (`cargo audit`)
- Les actions GitHub ne sont pas épinglées par SHA

### Recommandation

Ajouter :

1. **Dependabot** (`.github/dependabot.yml`) :
   ```yaml
   version: 2
   updates:
     - package_equosystem: cargo
       directory: "/"
       schedule:
         interval: weekly
     - package_equosystem: npm
       directory: "/web"
       schedule:
         interval: weekly
     - package_equosystem: github-actions
       directory: "/"
       schedule:
         interval: weekly
   ```

2. **CodeQL** dans CI :
   ```yaml
   - name: CodeQL Analysis
     uses: github/codeql-action/init@v3
     with:
       languages: rust
   - name: Autobuild
     uses: github/codeql-action/autobuild@v3
   - name: Perform CodeQL Analysis
     uses: github/codeql-action/analyze@v3
   ```

3. **cargo-audit** dans CI :
   ```yaml
   - name: Audit dependencies
     run: cargo install cargo-audit && cargo audit
   ```

4. **Épingler les actions par SHA** au lieu de tags (`actions/checkout@v5` → `actions/checkout@<sha>`)

### Priorité : **Haute** — sécurité

---

## Axe 8 : Documentation architecture (ADR)

### Constat

La documentation couvre l'usage (guides, référence CLI) mais pas les décisions architecturales.

### Recommandation

Créer `docs/adr/` avec des Architecture Decision Records :

```
docs/adr/
├── 0000-template.md
├── 0001-hand-written-parser.md       → Pourquoi un parseur manuel ?
├── 0002-sha256-graph-cache.md        → Pourquoi SHA-256 pour le cache ?
├── 0003-embedded-web-assets.md       → Pourquoi rust-embed ?
├── 0004-mcp-over-alternatives.md     → Pourquoi MCP pour l'assistant IA ?
├── 0005-dsl-design.md                → Conception du DSL .spec/.nfr
└── 0006-monorepo-structure.md        → Pourquoi un repo unique CLI+MCP+web ?
```

Template ADR :

```markdown
# ADR-000X : Titre

## Statut
Accepté / Proposé / Déprécié

## Contexte
Quelle est la situation qui pousse à une décision ?

## Décision
Quelle décision a été prise ?

## Conséquences
Quelles sont les conséquences positives et négatives ?
```

### Priorité : **Basse** — documentation

---

## Axe 9 : Extension des outils MCP

### Constat

Le serveur MCP expose 10 outils (`initialize_minter`, `guide`, `scaffold`, `format`, `validate`, `inspect`, `graph`, `list_specs`, `list_nfrs`, `search`, `assess`). Il manque :

- `coverage` — le CLI a `minter coverage` mais pas d'outil MCP
- `lock` / `ci` — gestion d'intégrité
- `watch` — surveillance en temps réel
- `ui` — lancer le dashboard

### Recommandation

Ajouter les outils manquants dans `src/mcp/tools/` :

```rust
#[tool(description = "Compute test coverage of spec behaviors")]
async fn coverage(&self, params: CoverageParams) -> Result<CallToolResult, ErrorData> {
    // Wrapper autour de core::commands::coverage
}

#[tool(description = "Generate or verify project integrity lock")]
async fn lock(&self, params: LockParams) -> Result<CallToolResult, ErrorData> {
    // Wrapper autour de core::commands::lock / ci
}
```

### Priorité : **Moyenne** — fonctionnalité

---

## Axe 10 : Performance et benchmarks

### Constat

5 benchmarks criterion existants mais seulement sur ubuntu et `continue-on-error: true`. Pas de benchmarks de régression.

### Recommandation

1. **Benchmark de régression** — comparer les performances entre versions :
   ```yaml
   - name: Benchmark
     run: cargo bench -- --save-baseline main
   - name: Compare to main
     run: cargo bench -- --baseline main
   ```

2. **Ajouter des benchmarks manquants** :
   - Parsing de gros fichiers (.spec de 1000+ behaviors)
   - Résolution de graphe avec nombreuses dépendances
   - Cache hit/miss ratios
   - WebSocket message throughput

3. **Benchmark en PR** — exécuter les benchmarks sur les PR pour détecter les régressions :
   ```yaml
   bench:
     if: github.event_name == 'pull_request'
     # ... comparer avec la branche de base
   ```

### Priorité : **Moyenne**

---

## Synthèse et priorisation

| # | Axe | Priorité | Effort | Impact |
|---|-----|----------|--------|--------|
| 1 | Modularisation du code | 🔴 Haute | Moyen | Maintenabilité |
| 3 | Pipeline CI/CD frontend | 🔴 Haute | Faible | Qualité |
| 7 | Sécurité supply chain | 🔴 Haute | Faible | Sécurité |
| 2 | Factorisation parseurs | 🟡 Moyenne | Faible | Maintenabilité |
| 4 | Gestion d'erreurs unifiée | 🟡 Moyenne | Moyen | Robustesse |
| 5 | Tests property-based | 🟡 Moyenne | Moyen | Robustesse |
| 9 | Extension outils MCP | 🟡 Moyenne | Faible | Fonctionnalité |
| 10 | Performance/benchmarks | 🟡 Moyenne | Moyen | Performance |
| 6 | Observabilité | 🟢 Basse | Moyen | Debug |
| 8 | Documentation ADR | 🟢 Basse | Faible | Knowledge |

### Roadmap suggérée

**Phase 1 (court terme)** :
- Axe 3 : CI frontend
- Axe 7 : Dependabot + CodeQL + cargo-audit
- Axe 2 : Factorisation parseurs

**Phase 2 (moyen terme)** :
- Axe 1 : Modularisation (state.rs, content.rs)
- Axe 4 : Gestion d'erreurs
- Axe 9 : Outils MCP manquants

**Phase 3 (long terme)** :
- Axe 5 : Property-based testing
- Axe 10 : Benchmarks de régression
- Axe 6 : Observabilité
- Axe 8 : ADR

---

*Document produit dans le cadre d'une analyse architecturale de minter v2.2.0.*
