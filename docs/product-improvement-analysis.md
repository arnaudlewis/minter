# Analyse fonctionnelle et conceptuelle — minter

> Complément à [`improvement-analysis.md`](improvement-analysis.md)
> Analyse du produit minter v2.2.0 : contrats, modèle de specs, authoring, NFR, tests et workflow agent.
> Date : 2026-04-09

## Résumé exécutif

Minter a une base produit claire et différenciante : un DSL court, un graphe de specs, des références NFR, une traçabilité par tags de tests, un dashboard et un assistant MCP. Le guide de rédaction des specs est également ambitieux : granularité, smells, observer/swap tests, classification FR/NFR et versioning.

Le principal risque n’est pas l’absence de fonctionnalités, mais **un écart entre le langage contractuel des docs et les garanties réellement exécutées** :

- `validate` vérifie la structure et la sémantique des specs, pas la conformité de l’implémentation ;
- `coverage` vérifie la présence de tags, pas la qualité ou l’exécution des tests ;
- `validate`, `lock`, `ci` et le dashboard peuvent produire des résultats différents pour le même projet ;
- une contrainte NFR peut être marquée « derived » ou « benchmark » sans que sa vérification corresponde à sa définition ;
- certaines règles documentées ne sont pas appliquées, notamment le containment NFR lorsque la spec n’a aucune référence au niveau spec ;
- le guide recommande des mécanismes qui n’existent pas encore dans le DSL, comme les behaviors paramétrés.

La recommandation principale est de **clarifier le contrat produit avant d’ajouter des concepts** : qu’est-ce que minter garantit, qu’est-ce que le runner de tests garantit, et qu’est-ce qui reste à vérifier manuellement ?

---

## 1. Modèle conceptuel actuel

### Modèle proposé pour rendre le produit lisible

```text
Project
├── Spec — une capacité ou un contrat de comportement
│   ├── Behavior — un résultat observable par un utilisateur ou un caller
│   │   ├── Given — préconditions et fixtures
│   │   ├── When — action et entrées
│   │   └── Then — postconditions et assertions
│   ├── depends on → Spec
│   └── references → NFRConstraint
├── NFRFile — contraintes de qualité
│   └── Constraint — metric ou rule + vérification
└── Test
    └── covers → Behavior   (tag @minter)
```

Cette représentation correspond mieux au code actuel que la formulation « behaviors that depend on other behaviors ». Dans le DSL, les dépendances sont déclarées au niveau **spec** avec `depends on`, pas entre behaviors.

### Points forts conceptuels

- **Unité behavioral compréhensible** : given/when/then est un modèle familier et facile à expliquer.
- **Séparation FR/NFR** : les comportements fonctionnels et les contraintes de qualité ont des fichiers et des modèles distincts.
- **Graphe de dépendances** : utile pour l’analyse d’impact et la coordination multi-specs.
- **Traçabilité tests/specs** : les tags donnent une réponse simple aux questions « quelles behaviors sont couvertes ? » et « quels tags sont orphelins ? ».
- **Assistant MCP** : le produit vise explicitement les auteurs assistés par IA, pas seulement les utilisateurs de CLI.
- **Dogfooding** : le dépôt contient ses propres specs et NFR, ce qui peut servir de laboratoire produit.

### Points à clarifier

- « Specs are the source of truth — never code » est trop absolu pour un produit qui doit aussi gérer les bugs, les systèmes existants et les specs incorrectes.
- « NFRs are enforced » ne correspond pas à une exécution automatique des vérifications NFR.
- « 1 behavior = 1 test » est une règle de workflow forte, alors que le scanner accepte plusieurs behaviors dans un tag et ne mesure pas la qualité des tests.
- « There is no type system » est ambigu : les aliases déclarent des formes d’entités, mais il n’y a pas de validation de types statique équivalente à un système de types.

---

## 2. Axes d’amélioration fonctionnels et conceptuels

### Axe prioritaire P0 — Fiabiliser les chemins de validation

**Priorité : Critique**

#### Constat confirmé par reproduction

Deux incohérences ont été reproduites sur des projets temporaires avec le binaire local :

1. Une spec référence `performance#does-not-exist`. Le premier `minter validate specs/` retourne 1 avec une erreur de cross-référence, puis le second retourne 0 sans changement des fichiers. Le cache est mis à jour avant la cross-validation NFR et ne conserve pas cet échec comme statut invalide.
2. Une spec contient `depends on b >= 2.0.0`, alors que `b` est en `1.0.0`. `minter validate specs/` retourne 1, mais `minter lock` puis `minter ci` retournent 0. Le lock résout les dépendances par nom et `ci` ne revérifie pas la contrainte de version.

Le dashboard utilise également une génération de lock distincte de la commande CLI ; son implémentation ne passe pas par le même validateur de tags.

#### Recommandations

- Faire passer toutes les commandes par une analyse projet partagée : parsing, sémantique, dépendances, NFR, tags et lock.
- Ne mettre en cache un succès qu’après toutes les validations.
- Faire de la cohérence des résultats un test d’intégration obligatoire entre `validate`, `lock`, `ci` et le dashboard.
- Ne pas ajouter de nouvelles commandes avant d’avoir restauré cette cohérence.

---

### Axe 1 — Définir précisément le contrat de garantie du produit

**Priorité : Haute**

#### Constat

La documentation utilise plusieurs formulations fortes :

- `docs/methodology.md` : « Specs are the source of truth — never code » et « NFRs are enforced » ;
- `docs/methodology.md` : un `validate` final « confirm[s] spec compliance » ;
- `docs/spec-agent.md` : « tests compile from specs, code compiles from specs + tests » ;
- `docs/lock-and-ci.md` présente `minter ci` comme un gate d’intégrité.

Or les commandes actuelles n’exécutent pas les tests ou les benchmarks. `minter ci` compare des hashes, résout des dépendances et vérifie des tags ; il ne prouve pas que l’implémentation respecte les behaviors ni que les contraintes NFR sont satisfaites.

#### Impact

Un projet peut avoir 100 % de couverture de tags, un lock aligné et un `minter ci` vert alors que les tests échouent ou qu’une contrainte NFR n’est pas vérifiée. Cela crée une confiance excessive dans le produit.

#### Recommandations

1. Introduire une matrice de garantie explicite :

| Niveau | Commande | Ce qui est garanti | Ce qui ne l’est pas |
|---|---|---|---|
| Syntaxe et sémantique | `minter validate` | DSL et règles locales | Conformité du code |
| Graphe et références | `minter validate --deep` | Dépendances et références NFR résolues | Seuils ou règles NFR satisfaites |
| Traçabilité | `minter coverage`, `minter ci` | Tags, hashes et couverture déclarée | Exécution ou qualité des tests |
| Exécution | Runner de tests externe | Tests réellement exécutés | Vérification par minter seul |

2. Remplacer les formulations absolues par une formulation comme :

> Minter garantit l’intégrité des specs, leur graphe et leur traçabilité. Le runner de tests et les vérifications NFR garantissent l’exécution du comportement.

3. Si le produit doit un jour « compiler » les tests, le documenter comme une fonctionnalité distincte, avec des exemples et des limites, plutôt que comme une propriété implicite du MCP.

---

### Axe 2 — Séparer lien NFR et vérification NFR

**Priorité : Haute**

#### Constat

Dans `src/core/commands/coverage.rs`, une contrainte NFR est marquée `Derived` dès qu’un behavior lié possède au moins un tag de test. Le rapport présente ensuite ce statut comme un succès `✓ ... [derived]`.

Les exemples illustrent le problème :

- `security#password-hashing` devient `[derived]` grâce au test `register-user`, qui vérifie une réponse HTTP mais pas le hashage ;
- `security#brute-force-protection` devient `[derived]` grâce au test de mot de passe incorrect, qui ne teste pas le lockout ;
- `performance#no-unbounded-queries` devient `[derived]` grâce au test `list-tasks`, qui ne vérifie pas les requêtes bornées.

La commande exécutée donne :

```text
cargo run -- coverage examples/specs/ --scan examples/tests/
Summary: 9/9 behaviors covered (100%)
```

avec plusieurs contraintes NFR marquées comme couvertes de manière dérivée.

Un deuxième exemple montre que même le statut `[benchmark]` ne prouve pas la conformité : `performance#throughput` exige `>= 500rps` pendant 10 minutes dans `examples/specs/nfr/performance.nfr`, alors que `examples/tests/performance.bench.ts` demande seulement 100 RPS pendant 5 minutes. Le tag est déclaré comme benchmark, sans vérification que les paramètres correspondent à la contrainte.

#### Impact

Un test fonctionnel peut faire apparaître une contrainte de sécurité ou de performance comme couverte sans aucune preuve que la contrainte est vérifiée.

#### Recommandations

1. Distinguer au minimum :
   - `uncovered` — aucune relation ;
   - `linked` — des behaviors liés sont taggés, mais la contrainte n’a pas de vérification directe ;
   - `verification_declared` — un benchmark, test statique ou test runtime est déclaré, sans résultat d’exécution ;
   - `verification_passed` — la vérification a effectivement réussi avec les paramètres de la contrainte ;
   - `verified` — résultat d’exécution connu et daté, si ce concept est ajouté au produit.
2. Ne pas afficher `linked` avec le même statut visuel de succès qu’une vérification directe.
3. Définir une politique CI : soit les NFR critiques exigent une vérification directe, soit `minter ci` reste explicitement un gate de traçabilité et non de qualité NFR.
4. Ajouter dans le rapport les preuves disponibles : fichier de benchmark, type de vérification, dernière exécution et statut.

---

### Axe 3 — Stabiliser le modèle des dépendances et du versioning

**Priorité : Haute**

#### Constat

Le modèle réellement implémenté est :

```text
Spec A depends on Spec B >= version
```

Le parseur et `src/core/deps.rs` ne supportent que des contraintes de version minimale `>=`. En revanche, `docs/methodology.md` parle de « behaviors that depend on other behaviors », et `docs/spec-agent.md` définit des règles de patch/minor/major sans définir précisément leur interaction avec les dépendances.

#### Impact

Une spec dépendante peut accepter silencieusement une version majeure incompatible. Le versioning des behaviors est documenté, mais la compatibilité inter-specs n’est pas suffisamment spécifiée.

#### Recommandations

1. Documenter le modèle comme **des dépendances entre specs**, pas entre behaviors.
2. Définir la sémantique semver attendue :
   - patch : aucune modification observable des behaviors ;
   - minor : ajout compatible ;
   - major : retrait, renommage ou changement sémantique incompatible.
3. Choisir et documenter une politique de dépendance : plage `>=` avec avertissement majeur, plage caret `^`, ou contrainte exacte. Ajouter des exemples de résolution et d’impact.
4. Aligner `methodology.md`, `spec-format.md`, `spec-agent.md` et les guides embarqués dans `src/core/content.rs`.

---

### Axe 4 — Rendre les assertions typées et distinguishables de la prose

**Priorité : Haute**

#### Constat

Le parseur ne connaît que `==`, `is_present`, `contains`, `in_range`, `matches_pattern` et `>=`. Les assertions non reconnues peuvent devenir `Assertion::Prose`.

Dans `src/core/parser/fr.rs`, le repli en prose n’est pas systématiquement rejeté. Par exemple, l’exemple suivant est présent dans `examples/specs/user-auth.spec` :

```text
assert expires_in > 0
```

L’opérateur `>` n’est pas supporté. `minter inspect examples/specs/user-auth.spec` affiche néanmoins :

```text
assertion types:
  equals: 5
  is_present: 2
  prose: 1
```

La validation passe donc avec une assertion mal formée transformée en prose. Les specs du dépôt utilisent aussi de nombreuses assertions prose comme `is empty`, `does not contain` ou `contains entry`, malgré la recommandation du guide de rester sous 20 % de prose.

#### Impact

Une faute de frappe d’opérateur peut être acceptée silencieusement, et la prose devient un refuge pour des assertions impossibles à exploiter mécaniquement.

#### Recommandations

1. Définir une syntaxe explicite pour la prose, par exemple `assert prose "..."`, afin que la prose soit intentionnelle.
2. Rejeter les opérateurs inconnus dans les assertions typées au lieu de les convertir implicitement.
3. Ajouter les opérateurs nécessaires au domaine : `>`, `<`, `<=`, `!=`, `is_empty`, `not_contains`, et éventuellement des assertions sur collections.
4. Ajouter un lint de ratio de prose et des tests de non-régression pour les opérateurs mal orthographiés.
5. Corriger ou documenter l’exemple `expires_in > 0` ; avec l’API actuelle, `assert expires_in >= 1` serait typé.

---

### Axe 5 — Corriger la règle de containment NFR et les exemples

**Priorité : Haute**

#### Constat

La documentation affirme que toute catégorie référencée au niveau behavior doit apparaître dans la section `nfr` de la spec. L’implémentation dans `src/core/validation/semantic.rs` contient toutefois :

```rust
if spec.nfr_refs.is_empty() {
    return;
}
```

Ainsi, si la spec n’a aucune référence NFR au niveau spec, la vérification est entièrement sautée.

L’exemple `examples/specs/user-auth.spec` contient des références `security#...` au niveau behavior mais aucune section `nfr` au niveau spec. Les commandes suivantes réussissent malgré cette contradiction :

```bash
cargo run -- validate examples/specs/
cargo run -- validate --deep examples/specs/user-auth.spec
```

#### Impact

La règle documentée n’est pas fiable, et l’exemple officiel normalise un contournement de la règle.

#### Recommandations

1. Choisir une sémantique unique :
   - soit le containment est obligatoire et l’exception est supprimée ;
   - soit les références behavior-only sont autorisées et la documentation est corrigée.
2. Si le containment reste obligatoire, ajouter `nfr security` dans `examples/specs/user-auth.spec` et ajouter des tests pour les deux cas.
3. Corriger les autres exemples conceptuellement ambigus, notamment le `tls-required` placé dans l’exemple `performance.nfr` de `docs/nfr-format.md` : une règle TLS relève plutôt de `security`.

---

### Axe 6 — Transformer le guide de rédaction des specs en playbook pratique

**Priorité : Moyenne**

#### Constat

`docs/authoring-guide.md` contient de bonnes heuristiques, mais elles sont parfois trop prescriptives ou incomplètes :

- seuils fixes comme 15 behaviors, 5 preconditions, 8 assertions ou 20 % de prose ;
- recommandation d’utiliser un « parameterized behavior with representative examples », alors que le DSL ne fournit pas de syntaxe documentée pour ce mécanisme ;
- peu d’exemples complets avant/après pour API, CLI, UI, worker ou agent ;
- peu de recommandations sur les comportements stateful, asynchrones, concurrentiels, paginés ou avec des erreurs multiples.

#### Recommandations

1. Ajouter un playbook avec des templates par type de produit :
   - API : ressource, verb, codes de statut, erreurs ;
   - CLI : commande, entrées, sortie, code de sortie ;
   - UI : interaction observable, état, accès clavier ;
   - worker : événement, charge utile, résultat observable ;
   - agent : intention, outil, résultat et échec.
2. Fournir des exemples avant/après pour chaque smell : compound, implementation leak, phase leak, ambiguous, non-verifiable.
3. Soit spécifier les `examples` ou `parameterized behavior`, soit retirer cette recommandation du guide.
4. Ajouter une checklist de revue : observer test, swap test, erreurs, cas limites, NFR, assertions typées, versioning et impact des dépendances.
5. Valider les exemples dans CI pour éviter qu’ils dérivent du DSL.

---

### Axe 7 — Aligner `assess` sur les smells documentés

**Priorité : Haute**

#### Constat

L’outil MCP `assess` implémente un sous-ensemble des règles du guide :

- comptage happy/error/edge ;
- mots-clés d’implémentation ;
- nombre total d’assertions ;
- description très courte ;
- absence globale d’error cases ;
- absence globale d’edge cases seulement si plus de deux happy paths ;
- absence de toute référence NFR si la spec a au moins trois behaviors.

Il ne détecte pas réellement plusieurs smells pourtant documentés : ambiguïté, NASA forbidden words, compound behavior, implicit preconditions, prose overuse, phase leak ou missing NFR par concern. Les missing error cases sont aussi déterminés globalement, pas pour chaque happy path.

#### Recommandations

1. Créer un catalogue de règles avec `rule_id`, `severity`, `confidence`, `evidence` et `suggested_fix`.
2. Aligner les règles sur `authoring-guide.md` et `guide_smells`.
3. Produire des suggestions par behavior plutôt qu’un simple compteur global.
4. Ajouter des tests pour les faux positifs des mots-clés et pour chaque règle documentée.
5. Distinguer clairement `validate` (validité) de `assess` (recommandations de qualité), sans promettre qu’un `assess` clean garantit une spec correcte.

---

### Axe 8 — Réviser la règle « 1 behavior = 1 test » et la signification de la couverture

**Priorité : Moyenne**

#### Constat

La méthodologie impose exactement un test par behavior et 100 % de couverture avant l’implémentation. Le scanner accepte en revanche plusieurs IDs dans un tag et ne vérifie pas que les tests sont non vides, pertinents ou exécutés.

#### Recommandations

1. Remplacer la règle absolue par une règle de traçabilité :
   - chaque behavior doit avoir au moins une couverture ;
   - plusieurs behaviors peuvent partager un scénario ;
   - plusieurs tests peuvent cibler un behavior ;
   - les tags orphelins restent une erreur.
2. Si une règle 1:1 est souhaitée, la présenter comme un style recommandé ou une option `--strict`, pas comme une invariant implicite.
3. Séparer « coverage déclarée » de « tests exécutés et verts » dans les docs et le dashboard.
4. Intégrer un runner de tests dans le workflow CI pour que la phase « all green » soit réellement vérifiée.

---

### Axe 9 — Clarifier la taxonomie FR/NFR et la conception des contraintes

**Priorité : Moyenne**

#### Constat

Les sept catégories sont fixes et le guide propose un arbre de décision FR/NFR utile, mais certains cas restent ambigus : authentification, sécurité, accessibilité, observabilité et fiabilité peuvent avoir à la fois un comportement fonctionnel et une contrainte qualité. Les blocs `verification` sont du texte libre et ne sont pas liés mécaniquement à un runner.

#### Recommandations

1. Formaliser trois objets : `Requirement`, `Constraint`, `Verification`.
2. Définir quand une exigence devient un comportement FR, une contrainte NFR ou les deux.
3. Prévoir soit des catégories extensibles, soit une politique claire pour les catégories personnalisées.
4. Associer chaque contrainte à un ou plusieurs modes de vérification et à un runner ou une procédure.
5. Corriger les exemples de taxonomie et documenter l’effet d’un override sur les obligations de test.

---

### Axe 10 — Organiser les specs du produit par capacités et auditer le dogfooding

**Priorité : Moyenne**

#### Constat

Le dépôt organise ses specs par modules internes (`cli/`, `core/commands/`, `grammar/`, `mcp/`) et contient des specs comme `cli-display` ou `mcp-response-format` qui décrivent des conventions internes. C’est pertinent pour des contrats techniques, mais cela diffère du guide qui demande que les specs mappent des capacités observables et évitent le leakage d’implémentation.

#### Recommandations

1. Distinguer explicitement :
   - **product specs** — capacités utilisateur ou agent ;
   - **internal contracts** — grammaire, formats de réponse, conventions d’affichage.
2. Organiser les product specs par capacité (`validate`, `coverage`, `graph`, `authoring`, `ci`, `dashboard`, `mcp`) plutôt que par arborescence du code.
3. Auditer régulièrement les specs avec `assess` et une revue humaine selon le guide.
4. Utiliser le dépôt lui-même comme jeu d’exemples de bonne et de mauvaise conception, avec des explications.

---

### Axe 11 — Améliorer l’onboarding et la cohérence des guides humains/agents

**Priorité : Moyenne**

#### Constat

Le getting started est centré sur l’agent, alors qu’un auteur débutant peut avoir besoin d’un parcours manuel. Les guides existent à la fois dans `docs/`, dans `src/core/content.rs` et dans `docs/spec-agent.md`, avec des formulations parfois différentes.

#### Recommandations

1. Ajouter deux parcours : « manuel en 15 minutes » et « assisté par agent ».
2. Ajouter un guide de revue de spec et de PR, pas seulement d’écriture.
3. Ajouter une section troubleshooting : shallow vs deep validation, configuration, tags, lock drift, NFR derived coverage.
4. Donner une source unique aux guides et générer ou synchroniser les versions CLI/MCP/documentaires.
5. Réviser `spec-agent.md` pour refléter les garanties réelles et les règles de qualité révisées.

---

### Axe 12 — Faire de l’analyse d’impact le cœur de l’expérience agent

**Priorité : Haute**

#### Constat

`validate` détecte déjà les behaviors ajoutés, supprimés ou modifiés. Le graphe fournit les dépendances inverses et le lock relie les tests aux behaviors. Ces informations sont plus directement utiles à l’évolution des contrats que l’ajout de nombreuses commandes MCP.

Le retrait de `coverage` du MCP était volontaire dans le commit `82db781`. Réintroduire `coverage`, `lock`, `watch` ou `ui` sans besoin produit élargirait le périmètre.

#### Recommandations

1. Quand `validate` retourne un changement de behavior, inclure :
   - le behavior et les sections modifiés ;
   - les specs qui en dépendent ;
   - les fichiers de tests taggés à réexaminer ;
   - la différence d’assertion quand elle est disponible.
2. Réutiliser le graphe et le lock pour calculer l’impact, sans nouvelle commande au premier stade.
3. Présenter ces informations comme une aide à la revue, pas comme une preuve que les tests doivent être supprimés automatiquement.

---

## 3. Vérifications effectuées

Les commandes suivantes ont été exécutées pendant l’analyse :

```bash
cargo run -- validate examples/specs/
cargo run -- validate --deep examples/specs/user-auth.spec
cargo run -- coverage examples/specs/ --scan examples/tests/
cargo run -- inspect examples/specs/user-auth.spec
cargo run -- ci
```

Résultats notables :

- la validation des exemples et la validation deep de `user-auth.spec` passent ;
- la couverture affiche 9/9 behaviors et plusieurs NFR `[derived]` ;
- `inspect` révèle une assertion `prose` dans l’exemple à cause de `expires_in > 0` ;
- `minter ci` passe sur le dépôt, ce qui illustre que le gate n’exécute pas les tests ou les vérifications NFR.

Repros supplémentaires confirmés sur fixtures temporaires :

- référence NFR inexistante : premier `validate` en échec, second en succès sans modification ;
- dépendance `>= 2.0.0` avec seulement `1.0.0` disponible : `validate` en échec, mais `lock` et `ci` en succès.

Les échecs Rust watch, frontend et CI mentionnés dans le rapport externe ne sont pas reproduits ici ; ils restent à qualifier séparément.

---

## 4. Synthèse et priorisation

| Axe | Sujet | Priorité |
|---|---|---|
| P0 | Cohérence de `validate`, `lock`, `ci` et du dashboard | Critique |
| 1 | Contrat de garantie et limites de `validate`/`ci` | Haute |
| 2 | Lien vs vérification des NFR | Haute |
| 3 | Dépendances et versioning | Haute |
| 4 | Assertions typées et prose | Haute |
| 5 | Containment NFR et exemples | Haute |
| 6 | Playbook de rédaction des specs | Moyenne |
| 7 | Alignement de `assess` | Haute |
| 8 | Règle 1 behavior = 1 test et couverture | Moyenne |
| 9 | Taxonomie FR/NFR et vérification | Moyenne |
| 10 | Organisation et dogfooding des specs | Moyenne |
| 11 | Onboarding et cohérence des guides | Moyenne |
| 12 | Analyse d’impact pour les agents | Haute |

### Roadmap suggérée

**Phase 0 — Fiabiliser les garanties**

- unifier `validate`, `lock`, `ci` et le dashboard ;
- corriger le cache des validations NFR et la résolution des versions ;
- containment NFR, assertions inconnues et exemples ;
- reformuler les garanties produit.

**Phase 1 — Analyse d’impact**

- relier behavior modifié, specs dépendantes et tests à réexaminer ;
- statuts de vérification NFR : déclaré, exécuté, réussi ;
- aligner `assess` et le guide de rédaction des specs.

**Phase 2 — Écosystème et exécution**

- taxonomie FR/NFR ;
- intégration au runner de tests ;
- dogfooding et onboarding.

La télémétrie, les ADR supplémentaires et l’élargissement du MCP restent différés.

## 5. Décisions produit à trancher

1. Minter est-il un validateur de specs, un compilateur de specs ou une plateforme de vérification comportementale ?
2. Les NFR sont-ils suivis par minter ou réellement exécutés par des runners externes ?
3. La règle 1 behavior = 1 test est-elle une obligation ou une recommandation ?
4. Les références NFR behavior-only sont-elles autorisées sans déclaration spec-level ?
5. Les specs doivent-elles décrire uniquement des capacités observables ou aussi des contrats internes ?
