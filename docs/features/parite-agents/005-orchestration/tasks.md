# Tâches · Déléguer et comparer des solutions

[Plan](plan.md) · [Contrats](contracts/orchestration.md) · [Recette](quickstart.md) · [Ordre des lots](../plan.md)

Une case cochée atteste la tâche du client dans les limites du [relevé de preuves](#preuves). Les critères de recette et la clôture du ticket restent distincts. Les chemins Rust sont des points d’intégration depuis la racine du dépôt. Les futurs scénarios et les livrables hors du client sont identifiés comme tels. Un chemin de contrat est relatif à ce lot.

## Phase 1 · Préparer la recette

- [ ] T134 [P] Préparer un parent, deux enfants, trois variantes, une panne partielle et un prix absent dans `crates/inser-agents/src/harness/mock/mission.rs`.

## Phase 2 · Établir le socle

- [ ] T135 Séparer capacités de délégation, création, inspection du plan et application des changements dans `crates/inser-agents/src/store/mod.rs`.
- [ ] T136 Relier tâche, tour, enfant et tentative par identité durable, sans rapprocher deux éléments sur leur titre dans `crates/inser-agents/src/review/missions.rs`.

La préparation des données peut avancer en parallèle avec T135. Vérifier le refus d’une capacité absente avant les parcours qui la requièrent. Commencer chaque US par son test en échec, terminer par les trois critères et le résultat mesurable indiqués.

<a id="us27"></a>

## Phase 3 · [US27 · Arrêter un seul sous-agent](spec.md#us27) · P0

Livrable après le socle. [FR-027 et AC-27.1 à .3](spec.md#us27) · [Contrat](contracts/orchestration.md#us27)

- [x] T137 [US27] Simuler deux enfants portant le même nom sur deux tours, un travailleur et les trois statuts d’arrêt dans `crates/inser-agents/src/store/tests/missions.rs`.
- [x] T138 [US27] Conserver tâche, tour et identifiant d’enfant, vérifier la capacité et relire le résultat ciblé dans `crates/inser-agents/src/thread/agents.rs`.
- [x] T139 [US27] Ajouter la méthode d’arrêt ciblé avec le tour observé et interdire tout repli vers une interruption globale dans `crates/inser-agents/src/harness/client.rs`.
- [x] T140 [US27] Séparer les catégories, ouvrir la bonne session et confirmer l’action avec le nom et le tour de la cible dans `crates/inser-agents-ui/src/review/agents_tab.rs`.

**Sortie** — [Recette SC-027](quickstart.md#us27). Sur deux enfants et une session autonome, exactement un enfant s’arrête. Zéro arrêt global en cas de refus, de fin concurrente ou de moteur incompatible.

<a id="us28"></a>

## Phase 4 · [US28 · Piloter les départs d’un plan de travailleurs](spec.md#us28) · P1

Livrable après le socle. [FR-028 et AC-28.1 à .3](spec.md#us28) · [Contrat](contracts/orchestration.md#us28)

- [x] T141 [US28] Vérifier les capacités dissociées, la pause pendant une admission et la fin d’un plan avec travail actif dans `crates/inser-agents/src/store/tests/missions.rs`.
- [x] T142 [US28] Conserver les états du plan et des sessions séparément, calculer la cause d’attente et relire après toute commande incertaine dans `crates/inser-agents/src/review/missions.rs`.
- [x] T143 [US28] Vérifier séparément les droits de lire les travailleurs, de les lancer, de consulter l’état et de contrôler un plan dans `crates/inser-agents/src/store/mod.rs`.
- [x] T144 [US28] Rendre dépendances, tentatives et portée de chaque commande, avec accès au dossier et aux preuves du travailleur dans `crates/inser-agents-ui/src/review/mission_tab.rs`.

**Sortie** — [Recette SC-028](quickstart.md#us28). Dans le plan à trois étapes, zéro départ pendant la pause et zéro départ dépendant d’un échec. La pause conserve A en cours. L’arrêt global demande un accord distinct qui précise les interruptions possibles.

<a id="us29"></a>

## Phase 5 · [US29 · Borner et vérifier un objectif persistant](spec.md#us29) · P1

Livrable après le socle. [FR-029 et AC-29.1 à .3](spec.md#us29) · [Contrat](contracts/orchestration.md#us29)

- [x] T145 [US29] Tester les deux continuations, la preuve périmée, un coût absent et la pause persistante dans `crates/inser-agents/src/store/tests/goals.rs`.
- [x] T146 [US29] Distinguer limites admises, simples estimations et vérification de la révision, relire l’objectif réel après reconnexion dans `crates/inser-agents/src/thread/goals.rs`.
- [x] T147 [US29] Raccorder les limites et vérifications effectivement annoncées, tester le profil sans objectif et conserver le mode courant dans `crates/inser-agents/src/harness/contract.rs`.
- [x] T148 [US29] Exposer condition, coût inconnu, motif d’arrêt et confirmation des limites avant poursuite dans `crates/inser-agents-ui/src/thread/goal_confirm.rs`.

**Sortie** — [Recette SC-029](quickstart.md#us29). Pour un succès, un plafond atteint et une pause après redémarrage, zéro continuation au-delà de la borne et zéro objectif réussi sans preuve sur la bonne version.

<a id="us30"></a>

## Phase 6 · [US30 · Lancer une consigne sur plusieurs moteurs](spec.md#us30) · P1

Livrable après le socle. [FR-030 et AC-30.1 à .3](spec.md#us30) · [Contrat](contracts/orchestration.md#us30)

- [x] T149 [US30] Simuler trois admissions dont une incertaine, un changement de HEAD et une tentative répétée dans `crates/inser-agents/src/store/tests/sessions.rs`.
- [x] T150 [US30] Figer le lot et sa révision, réserver les copies indépendantes et rapprocher chaque démarrage de sa tentative dans `crates/inser-agents/src/new_session.rs`.
- [x] T151 [US30] Vérifier le point de départ réel de chaque copie et rapprocher chaque tâche du bon groupe après perte de réponse dans `crates/inser-agents/src/store/sessions.rs`.
- [ ] T152 [US30] Valider avec l’hôte l’attribution d’une base immuable avant admission selon `contracts/orchestration.md`. Refuser toute option qui ne garantit cette base qu’après le début des écritures.
- [x] T153 [US30] Ajouter la sélection multiple, le récapitulatif des différences et l’ouverture du groupe dans les volets disponibles dans `crates/inser-agents-shell/src/quick_start.rs`.

**Sortie** — [Recette SC-030](quickstart.md#us30). Un lancement à trois moteurs crée trois copies distinctes à base identique. Un échec puis une reprise ciblée ne redémarrent aucun des deux succès.

<a id="us31"></a>

## Phase 7 · [US31 · Comparer les preuves de chaque essai](spec.md#us31) · P1

Dépend de [US30](spec.md#us30). [FR-031 et AC-31.1 à .3](spec.md#us31) · [Contrat](contracts/orchestration.md#us31)

- [x] T154 [US31] Tester agrégation par tentative, données de prix inconnues et devises ou mesures non comparables dans `crates/inser-agents/src/usage_summary.rs`.
- [x] T155 [US31] Projeter les essais et les résultats par version, conserver la provenance du test et invalider les preuves anciennes dans `crates/inser-agents/src/review/missions.rs`.
- [x] T156 [US31] Identifier les versions des diffs et des résultats de test, marquer les résultats incompatibles ou périmés dans `crates/inser-agents/src/thread/changes.rs`.
- [x] T157 [US31] Afficher les colonnes comparables, les états partiels et les accès directs au diff, au test et à l’essai dans `crates/inser-agents-shell/src/session_panes.rs`.

**Sortie** — [Recette SC-031](quickstart.md#us31). Les trois colonnes renvoient à leur propre révision. Un tarif absent, un test non exécuté et un résultat devenu ancien produisent trois indications différentes.

<a id="us32"></a>

## Phase 8 · [US32 · Appliquer une solution et conserver les autres](spec.md#us32) · P1

Dépend de [US31](spec.md#us31). [FR-032 et AC-32.1 à .3](spec.md#us32) · [Contrat](contracts/orchestration.md#us32)

- [x] T158 [US32] Vérifier un projet modifié, le favori changé, une réponse perdue après application et les autres variantes intactes dans `crates/inser-agents/src/review/actions.rs`.
- [x] T159 [US32] Associer le favori à son point de sauvegarde, réutiliser l’application confirmée et conserver l’état de réconciliation par essai dans `crates/inser-agents/src/review/missions.rs`.
- [x] T160 [US32] Réutiliser la confirmation d’application seulement sur le point sélectionné et relire le reçu sans modifier les autres copies dans `crates/inser-agents/src/review/actions.rs`.
- [x] T161 [US32] Séparer choix, aperçu et application locale avec accès aux autres solutions après succès ou refus dans `crates/inser-agents-ui/src/review/review_actions.rs`.

**Sortie** — [Recette SC-032](quickstart.md#us32). Après sélection de B parmi trois solutions, le projet correspond au seul diff accepté. Les deux autres versions restent récupérables et une confirmation dupliquée ne réapplique rien.

<a id="us33"></a>

## Phase 9 · [US33 · Vérifier et assembler des contributions complémentaires](spec.md#us33) · P2

Dépend de [US28](spec.md#us28). [FR-033 et AC-33.1 à .3](spec.md#us33) · [Contrat](contracts/orchestration.md#us33)

- [x] T162 [US33] Simuler une séquence de dépendances, un conflit, une reprise d’assemblage et un hôte privé de cette fonction dans `crates/inser-agents/src/store/tests/missions.rs`.
- [x] T163 [US33] Définir la proposition immuable et l’accord de l’hôte pour la vérification, les plafonds et la récupération d’une copie intermédiaire dans `crates/inser-agents/src/review/missions.rs`.
- [x] T164 [US33] Spécifier et valider sur double d’hôte la nouvelle capacité de matérialisation, sa reprise et l’absence de méthode historique dans `crates/inser-agents/src/harness/contract.rs`.
- [ ] T165 [US33] Réaliser côté hôte l’admission bornée, la vérification des dépendances et la récupération de la copie décrites dans `contracts/orchestration.md`. Conserver un parcours manuel sur l’hôte de référence.
- [x] T166 [US33] Présenter les preuves par tentative, le blocage, la révision de la proposition et l’alternative manuelle dans `crates/inser-agents-ui/src/review/mission_tab.rs`.

**Sortie** — [Recette SC-033](quickstart.md#us33). Une mission à deux producteurs et un dépendant exécute ce dernier seulement sur une copie de leur code vérifié. Un conflit ou un budget obligatoire indisponible bloque le départ.

## Phase 10 · Vérification croisée

- [ ] T167 [P] Créer le scénario `e2e/3-difficile/D35-comparer-trois-essais.yaml` couvrant une consigne, trois démarrages, une tentative reprise, un prix absent et le choix d’une solution.
- [ ] T168 Vérifier la dégradation sur Bash et Kernel sans assemblage ni budget commun, sans bloquer la consultation dans `crates/inser-agents/src/store/tests/missions.rs`.
- [ ] T169 Exécuter les vérifications de [quickstart.md](quickstart.md), consigner capacités, résultats observés, captures expurgées et limites par US. Vérifier la [définition de fini](../checklists/requirements.md) avant de cocher.

## Ordre et parallélisme

Les numéros de phase facilitent le suivi. L’ordre impératif suit les dépendances de chaque US. Les phases indépendantes peuvent avancer après le socle quand elles ne modifient pas les mêmes fichiers. T167 peut être préparée en parallèle de T168. Les actions à effet externe se vérifient sur doubles ou dans un environnement de recette autorisé.

<a id="preuves"></a>

## Preuves du 18 décembre 2026

Les familles de tests indiquées ont sélectionné des tests réussis lors des trois passages de `INSER_HARNESS=mock cargo test --workspace --locked --no-fail-fast` sur l’arbre de `01bebbe`. Les preuves sur double ne valent pas une recette avec fournisseur ou forge réels. Les contrôles sur Kernel 0.6.1 en français et 0.6.8 en anglais utilisent des moteurs d’agent locaux de test.

| Tâches | Repères dans les tests | Portée |
| --- | --- | --- |
| T137 à T140 | `agent_stop`, `agents_tab::` | Ciblage et absence de repli global sur double. |
| T141 à T144 | `::us28::`, `review::mission_tab::departures` | Droits de lecture et de contrôle séparés. |
| T145 à T148 | `::goals::`, `thread::goal_confirm` | Conditions, limites et refus sur double. |
| T149 à T151, T153 | `::comparison::` | Comparaison des tentatives et traitement des admissions incertaines côté client. |
| T154 à T157 | `usage_summary::`, `missions::evidence`, `thread::changes::versions`, `session_panes::evidence::tests::us31` | Mesures non comparables et preuves par tentative. |
| T158 à T161 | `comparison_apply`, `review::review_actions::tests::us32`, `session_panes::evidence::tests::us32` | Choix et rapprochement des reçus sur double. Application refusée sur les hôtes actuels. |
| T162 à T164, T166 | `::assembly::` | Capacité, règles de composition et refus du client. Réalisation par l’hôte encore ouverte. Assemblage manuel sur les hôtes actuels. |
