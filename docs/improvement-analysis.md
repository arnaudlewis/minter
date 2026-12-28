# Analyse architecturale et axes d'amélioration — minter

> Document technique — analyse de la codebase minter v2.2.0
> Date : 2026-04-09
>
> Complément produit : [Analyse fonctionnelle et conceptuelle](product-improvement-analysis.md)

## Table des matières

1. [Vue d'ensemble](#1-vue-densemble)
2. [Axe prioritaire P0 : Unifier validation, tags et lock](#axe-prioritaire-p0--unifier-validation-tags-et-lock)
3. [Axe 1 : Modularisation du code](#axe-1--modularisation-du-code)
4. [Axe 2 : Factorisation des parseurs](#axe-2--factorisation-des-parseurs)
5. [Axe 3 : Pipeline CI/CD frontend](#axe-3--pipeline-cicd-frontend)
6. [Axe 4 : Gestion d'erreurs unifiée](#axe-4--gestion-derreurs-unifiée)
7. [Axe 5 : Tests property-based pour les parseurs](#axe-5--tests-property-based-pour-les-parseurs)
8. [Axe 6 : Observabilité et télémétrie](#axe-6--observabilité-et-télémétrie)
9. [Axe 7 : Sécurité de la chaîne d'approvisionnement](#axe-7--sécurité-de-la-chaîne-dapprovisionnement)
10. [Axe 8 : Documentation architecture (ADR)](#axe-8--documentation-architecture-adr)
11. [Axe 9 : Analyser l’impact des changements de specs](#axe-9--analyser-limpact-des-changements-de-specs)
12. [Axe 10 : Performance et benchmarks](#axe-10--performance-et-benchmarks)
13. [Synthèse et priorisation](#synthèse-et-priorisation)

---

## 1. Vue d'ensemble

### Stack technique

| Composant | Technologie | Taille approximative |
|-----------|-----------|---------------------|
| CLI Rust | Rust 2024, clap, tokio, axum | ~17 000 lignes |
| Serveur MCP | rmcp 0.16 | ~2 000 lignes |
| Frontend web | React 19, TypeScript, Vite, Tailwind | ~4 000 lignes |
| Tests | assert_cmd, vitest, benchmarks Rust (`harness = false`) | ~5 000 lignes |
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
- Benchmarks Rust personnalisés pour mesurer la latence de validation
- Tests d'intégration complets avec `assert_cmd`
- Documentation riche et structurée (15+ fichiers dans `docs/`)
- Serveur MCP fonctionnel avec 10+ outils exposés
- Dashboard web temps réel via WebSocket

---

## Axe prioritaire P0 : Unifier validation, tags et lock

### Constat

`validate`, `lock`, `ci`, le dashboard et le MCP ne partagent pas toujours les mêmes règles. Deux repros ont été confirmés sur des fixtures locales :

1. **Référence NFR inexistante** : le premier `minter validate specs/` échoue avec `Constraint 'does-not-exist' not found`, puis le second retourne 0 sans modification des fichiers. `update_graph_cache` est appelé avant la cross-validation NFR et marque l'entrée comme valide sans intégrer ces erreurs au statut mis en cache.
2. **Version de dépendance incompatible** : avec `depends on b >= 2.0.0` et `b` en `1.0.0`, `validate` retourne 1, mais `lock` puis `ci` retournent 0. `lock` résout les noms sans vérifier les contraintes de version et `ci` compare surtout les chemins des dépendances.

Le dashboard possède aussi une implémentation de génération de lock distincte de `minter lock` ; elle ne passe pas par le même `validate_tags`, ce qui peut accepter des tags que la CLI refuse.

### Recommandations

- Créer une analyse projet unique, réutilisée par `validate`, `lock`, `ci`, le dashboard et le MCP.
- Ne mettre en cache un résultat valide qu'après toutes les validations, y compris les cross-références NFR.
- Faire passer `lock` et `ci` par le même résolveur de dépendances et le même validateur de tags.
- Ajouter des tests de non-régression pour les deux repros ci-dessus et pour la génération de lock depuis le dashboard.

### Priorité : **Critique** — fiabilité des garanties

---

## Axe 1 : Modularisation du code

### Constat

Plusieurs fichiers dépassent la taille recommandée (500-800 lignes). La modularisation doit rester ciblée sur les duplications fonctionnelles, pas devenir une refonte générale :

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

Ou externaliser les textes en fichiers `.md` embarqués via `include_str!` :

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

Ajouter un job frontend dans `.github/workflows/ci.yml` avec `npm ci`, `npm run lint`, `npm run test` et `npm run build`.

Vite est déjà configuré avec `outDir: "../src/core/web/assets"` et `emptyOutDir: true` : le build écrit directement les assets embarqués. Ne pas ajouter de script `rm`/`cp` qui supprimerait ou dupliquerait ces fichiers. Si une vérification de synchronisation est souhaitée, comparer le diff Git après le build, sans chemin de sortie alternatif.

### Priorité : **Haute** — qualité et fiabilité

---

## Axe 4 : Gestion d'erreurs unifiée

### Constat

La gestion des erreurs est inconsistante :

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
     - package_ecosystem: cargo
       directory: "/"
       schedule:
         interval: weekly
     - package_ecosystem: npm
       directory: "/web"
       schedule:
         interval: weekly
     - package_ecosystem: github-actions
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

## Axe 9 : Analyser l’impact des changements de specs

### Constat

Le retrait de l’outil MCP `coverage` était volontaire dans le commit `82db781` (`feat(mcp)!: refactor MCP as spec authoring assistant`). Réintroduire `coverage`, `lock`, `watch` ou `ui` élargirait le périmètre sans résoudre le problème central.

Les données nécessaires à l’analyse d’impact existent déjà : détection des behaviors modifiés dans `validate`, graphe de dépendances inverses et mapping tests/behaviors dans le lock.

### Recommandation

- Enrichir la réponse de `validate` avec le behavior modifié, les specs dépendantes et les fichiers de tests à réexaminer.
- Quand les assertions sont disponibles, montrer la différence entre l’ancienne et la nouvelle assertion.
- Réutiliser le graphe et le lock existants avant d’ajouter de nouvelles commandes MCP.

### Priorité : **Haute produit**, sans élargissement immédiat du MCP

---

## Axe 10 : Performance et benchmarks

### Constat

Le projet contient cinq benchmarks Rust avec `harness = false`, pas Criterion. Ils s’exécutent sur Ubuntu avec `continue-on-error: true`, sans comparaison automatique de régression.

### Recommandation

1. Utiliser les harness existants pour mesurer les scenarios de cache, de découverte et de validation.
2. Ne pas copier des commandes Criterion (`--save-baseline`, `--baseline`) sans ajouter explicitement cette dépendance et adapter les harness.
3. Si une comparaison de régression est souhaitée, choisir d’abord le format de mesure avec les benchmarks actuels, puis l’automatiser en CI.
4. Conserver les benchmarks non bloquants au début, tout en conservant leurs résultats pour diagnostiquer les régressions.

### Priorité : **Moyenne**

---

## Synthèse et priorisation

| # | Axe | Priorité | Effort | Impact |
|---|-----|----------|--------|--------|
| P0 | Unifier validation, tags et lock | 🔴 Critique | Moyen | Fiabilité |
| 3 | Pipeline CI/CD frontend | 🔴 Haute | Faible | Qualité |
| 9 | Analyse d’impact des specs | 🟡 Haute produit | Moyen | Expérience agent |
| 1 | Modularisation ciblée | 🟡 Moyenne | Moyen | Maintenabilité |
| 7 | Sécurité supply chain | 🟡 Moyenne | Faible | Sécurité |
| 2 | Factorisation parseurs | 🟡 Moyenne | Faible | Maintenabilité |
| 4 | Gestion d'erreurs unifiée | 🟡 Moyenne | Moyen | Robustesse |
| 5 | Tests property-based | 🟢 Basse | Moyen | Robustesse |
| 10 | Performance/benchmarks | 🟢 Basse | Moyen | Performance |
| 6 | Observabilité | 🟢 Différer | Moyen | Debug |
| 8 | Documentation ADR | 🟢 Différer | Faible | Knowledge |

### Roadmap suggérée

**Phase 1 (court terme)** :
- Axe P0 : unifier validation, tags, dépendances et lock
- Axe 3 : CI frontend avec le build Vite existant, sans script de suppression/copie

**Phase 2 (moyen terme)** :
- Axe 9 : analyse d’impact des changements de specs pour les agents
- Axe 1 : modularisation ciblée des duplications réelles
- Axe 2 et 4 : factorisation et gestion d’erreurs si elles servent P0

**Phase 3 (différée)** :
- Axe 5 : property-based testing
- Axe 7 : sécurité supply chain
- Axe 10 : benchmarks de régression
- Axe 6 et 8 : télémétrie et ADR, à différer
- Pas d’élargissement immédiat du MCP avec coverage/lock/watch/ui

---

*Document produit dans le cadre d'une analyse architecturale de minter v2.2.0.*
