# Assemblage vérifié d’une mission (US33)

[Spécification US33](features/parite-agents/005-orchestration/spec.md#us33) · [Contrat](features/parite-agents/005-orchestration/contracts/orchestration.md#us33) · [Tâches T162 à T166](features/parite-agents/005-orchestration/tasks.md#us33)

Une mission a deux producteurs A et B et un dépendant C. L’assemblage réunit les tentatives retenues de A et B dans une copie de revue isolée. Il contrôle cette copie, puis démarre C dessus. Le projet et les copies des contributions ne changent jamais.

## État par hôte

| Hôte | Comportement | Appels |
|---|---|---|
| Kernel de référence, Bash, tout hôte réel | Mode manuel explicite dans l’onglet Mission (« Assemblage vérifié » › « Mode manuel ») : marche à suivre et contributions connues | Aucun. Ni `harness_plan_assembly`, ni `harness_budget_pool`, ni RPC nouveau |
| Double strict en mémoire (`INSER_HARNESS=mock` et `INSER_MOCK_ASSEMBLY=us33`) | Fonction complète : proposition, accord, réservation, copie, reprise, contrôles, départ du dépendant | Interface Rust `AssemblyHost` uniquement, aucun RPC |

L’ancienne section « Prévisualiser l’assemblage » (AC-5.1) n’a pas changé. Elle n’apparaît que si l’inventaire d’un hôte annonce `harness_plan_assembly`, ce que le Kernel de référence ne fait pas. Le mode manuel US33 n’en dépend pas.

## Contrat proposé (`crates/inser-agents/src/harness/contract/assembly.rs`)

Ce contrat n’est servi par aucun hôte réel. Avant d’en brancher un, il faut vérifier un futur `assemblyProtocol = 1` sur le paquet cible.

| Opération | Garantie exigée |
|---|---|
| `snapshot(mission)` | Base, graphe, toutes les tentatives (y compris les précédentes), contrôles et plafonds |
| `propose(request)` | Version attribuée par l’hôte, idempotente pour un même ensemble de tentatives retenues. Chaque tentative retenue (`AttemptRef`) porte son numéro, son point final et l’empreinte de ses fichiers : une tentative en cours qui aboutit (même numéro) est un nouveau résultat, donc une nouvelle version. Strict : la dernière tentative de chaque producteur, avec son résultat actuel |
| `reserve(key, limits)` | Tout ou rien, idempotent par proposition. Refus sur une proposition caduque |
| `materialize(call)` | Copie isolée, idempotente par proposition. Empreinte attendue vérifiée. Refusée sans réservation, en cas de conflit ou si une contribution a changé de résultat |
| `read(key)` | Lecture par identifiant : `NotCreated`, `Pending` ou `Found` |
| `check(copy, spec)` | Preuve liée à l’identifiant et à l’empreinte de la copie |
| `start_dependent(start)` | Départ uniquement sur la copie de la proposition courante, avec réservation et preuves passées émises par l’hôte. Refusé si une contribution n’est plus réussie (échec, borne) ou a changé |
| `retry_attempt(mission, node)` | Nouvelle tentative. La précédente reste lisible |

`HostError::Lost` signale un effet incertain. Inser fait alors une lecture et ne relance jamais l’écriture. `HostError::Unsupported` fait basculer la mission en mode manuel.

## Logique (`crates/inser-agents/src/review/assembly*`)

Le module est accessible par `inser_agents::review::missions::assembly`.

- `merge` : comparaison réelle des contenus en mémoire, à trois voies (base, plus longue sous-suite commune). Deux contributions qui touchent la même zone avec des contenus différents produisent un conflit avec chemin, ligne et étapes. Des changements identiques ne comptent qu’une fois. La comparaison est bornée à 2 000 lignes par fichier.
- `proposal` : `Proposal` est immuable (champs privés) et son empreinte SHA-256 couvre tout son contenu. Elle porte la version de l’hôte, la version qu’elle remplace, les prérequis transitifs, les tentatives retenues, les contrôles, les plafonds, l’empreinte assemblée attendue et les blocages. Blocages possibles : cycle, prérequis inconnu, tentative absente, en échec, en cours ou hors borne, autre base, point final absent, conflit, fichier trop grand, aucun contrôle, plafond obligatoire inconnu ou non garanti.
- `flow` : `AssemblyFlow` couvre l’accord sur la version et l’empreinte vues, la réservation, la matérialisation et la réconciliation. Un reçu incomplet ou contradictoire rend l’état incertain : seule une lecture est alors permise. Les contrôles s’exécutent une seule fois par copie. Le dépendant n’est admis que si la copie de la version courante a passé tous ses contrôles. Un nouveau résultat crée une nouvelle version : l’ancienne passe dans l’historique avec sa copie et ses preuves, désormais obsolètes. Si l’hôte rapporte ensuite qu’une tentative retenue a échoué ou dépassé une borne (même tentative), `drift()` ajoute ce blocage : la proposition reste lisible, mais l’accord, l’assemblage et le départ sont refusés, et la nouvelle tentative de l’étape est proposée (`retryable()`, jamais pour une tentative en cours). Les compteurs d’appels servent de preuve.
- `labels` : libellés anglais puis français.
- `Assemblies` : store GPUI global, un déroulé par appel de plan (`{task_id}/{call}`). Le double est retenu seulement si `host_requested(mock actif, INSER_MOCK_ASSEMBLY) == true`.

## Vue (`crates/inser-agents-ui/src/review/mission_tab/assembly.rs`)

La section « Verified assembly / Assemblage vérifié » se place après les départs (US28). Sous une mission pilotée vivante (DEV-INS-8), le tableau gouverne : le mode manuel n’y est pas répété, mais le déroulé d’un hôte capable reste montré. Chaque ligne porte un nœud d’accessibilité étiqueté et chaque action est un bouton accessible au clavier. Identifiants : `assembly-status`, `assembly-notice`, `assembly-proposal`, `assembly-history-*`, `assembly-prereq-*`, `assembly-attempt-*`, `assembly-limit-*`, `assembly-blocker-*`, `assembly-check-*`, `assembly-copy`, `assembly-proof-*`, `assembly-dependent-*`, `assembly-isolation`, boutons `assembly-retry-<étape>`, `assembly-agree`, `assembly-assemble`, `assembly-reconcile`, `assembly-checks`, `assembly-admit-*`, `assembly-refresh`. En mode manuel : `assembly-manual-line-*` et `assembly-manual-node-*`.

## Scénarios rendables (captures réservées au coordinateur)

La fixture `assembly_fixture(cx, host)` se trouve dans `crates/inser-agents-ui/src/review/mission_tab/assembly/tests.rs`. Elle ouvre une fenêtre de 760 × 3 000 px sur l’onglet Mission d’un coordinateur dont le plan `p1` contient Data schema, Export route et Export tests (après les deux premières). `fixture_host(true)` fournit le scénario avec conflit, `fixture_host(false)` le scénario compatible, `None` un hôte réel.

1. Conflit : état « Bloquée », blocage `src/lib.rs` ligne 2, bouton « Demander une nouvelle tentative de Export route ».
2. Proposition révisée : « Proposition v2 … remplace v1 », historique v1 caduque, tentative 1 de B lisible comme « tentative précédente ».
3. Coupure après création (`Fault::LoseAfterCreate`) : état incertain, seul « Relire la copie » est proposé, puis « retrouvée par lecture, non recréée ».
4. Copie vérifiée : preuves par contribution, contrôle « réussi sur la copie … », bouton « Démarrer Export tests sur la copie vérifiée ».
5. Dépendant démarré.
6. Hôte réel : « Mode manuel » et marche à suivre.
7. Borne atteinte après vérification (`fixture_host(false)`, valider, assembler, contrôler, puis `host.set_outcome("b", AttemptOutcome::OverLimit { limit: "tokens".into() })` et « Relire la mission ») : « Bloquée », blocage « b tentative 1 borne atteinte : tokens. », aucun bouton de départ, bouton « Demander une nouvelle tentative de Export route ».

Chaque étape s’affiche en anglais, puis en français avec `with_language(Language::French, …)`. Le test `mission_us33_parcours_complet_sur_double` enchaîne les étapes 1 à 5. `mission_us33_hote_reel_mode_manuel` couvre l’étape 6, `mission_us33_borne_apres_verification_bloque_le_dependant` l’étape 7.

Démonstration dans l’application (non lancée par l’agent) : `INSER_DATA_DIR=<dossier temporaire> INSER_HARNESS=mock INSER_MOCK_ASSEMBLY=us33 cargo run -p inser-agents-shell --example agents`. Ouvre ensuite l’onglet Mission d’un plan. Le double se rattache à la première mission consultée.

## Limites

- Aucun hôte réel n’offre ce contrat. Sur les hôtes réels, le résultat se limite au mode manuel.
- La suppression de fichiers par une contribution n’est pas modélisée. Le double n’exécute pas de vraie commande : son contrôle lit le contenu assemblé en mémoire.
- Une proposition caduque garde sa réservation chez le double. La libération est laissée au futur contrat hôte.
- Après un redémarrage, le déroulé n’est pas persisté. La copie et les départs sont relus chez l’hôte, et la réservation est redemandée de façon idempotente.
- Le contrat est synchrone, car le seul hôte qui le sert est en mémoire. Un hôte réel demandera une version asynchrone avec E/S dans `inser-core`.
