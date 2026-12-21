# Tâches · Terminer une revue GitHub

[Plan](plan.md) · [Contrats](contracts/github.md) · [Recette](quickstart.md) · [Ordre des lots](../plan.md)

Une case cochée atteste la tâche du client dans les limites du [relevé de preuves](#preuves). Les critères de recette et la clôture du ticket restent distincts. Les chemins Rust sont des points d’intégration depuis la racine du dépôt. Les futurs scénarios et les livrables hors du client sont identifiés comme tels. Un chemin de contrat est relatif à ce lot.

## Phase 1 · Préparer la recette

- [ ] T055 [P] Reproduire deux PR homonymes, deux têtes, deux pages de commentaires et une réponse perdue après effet dans `crates/inser-agents/src/harness/mock/fixtures.rs`.

## Phase 2 · Établir le socle

- [ ] T056 Séparer identité GitHub, observations datées, permissions de lecture et opérations publiques dans le backend dans `crates/inser-core/src/session_panel.rs`.
- [ ] T057 Préparer les contrôles de fraîcheur et de destination ainsi que la réconciliation des confirmations détachées dans `crates/inser-agents/src/review/actions.rs`.

La préparation des données peut avancer en parallèle avec T056. Vérifier le refus d’une capacité absente avant les parcours qui la requièrent. Commencer chaque US par son test en échec, terminer par les trois critères et le résultat mesurable indiqués.

<a id="us11"></a>

## Phase 3 · [US11 · Lier la bonne PR à la session](spec.md#us11) · P0

Livrable après le socle. [FR-011 et AC-11.1 à .3](spec.md#us11) · [Contrat](contracts/github.md#us11)

- [x] T058 [US11] Tester le dépôt principal distinct du worktree, le fork homonyme et les réponses absentes ou ambiguës dans `crates/inser-core/src/session_panel.rs`.
- [x] T059 [US11] Résoudre séparément lien publié, sélection manuelle et suggestion de branche, puis stocker le rattachement par session dans `crates/inser-core/src/session_panel.rs`.
- [ ] T060 [US11] Conserver le choix explicite par tâche, interpréter le reçu de publication et invalider la projection au changement de compte dans `crates/inser-agents/src/store/sessions.rs`.
- [ ] T061 [US11] Afficher les candidats qualifiés, le lien actif, le retrait local et l’âge du dernier état dans `crates/inser-agents-shell/src/session_panel.rs`.

**Sortie** — [Recette SC-011](quickstart.md#us11). Sur deux dépôts homonymes, un fork et deux branches locales, les quatre ouvertures retrouvent la PR attendue. Aucune écriture distante n’est émise.

<a id="us12"></a>

## Phase 4 · [US12 · Suivre la CI sur la révision courante](spec.md#us12) · P0

Dépend de [US11](spec.md#us11). [FR-012 et AC-12.1 à .3](spec.md#us12) · [Contrat](contracts/github.md#us12)

- [x] T062 [US12] Simuler deux commits, une relance de contrôle, le quota de lecture et les réponses hors ordre dans `crates/inser-core/src/session_panel.rs`.
- [x] T063 [US12] Charger les contrôles par révision, distinguer les essais, borner la fréquence et dédupliquer les transitions observées dans `crates/inser-core/src/session_panel.rs`.
- [ ] T064 [US12] Mutualiser la surveillance des contrôles entre fenêtres, stopper les lectures devenues inutiles et appliquer les temporisations de la forge dans `crates/inser-agents/src/store/connect.rs`.
- [ ] T065 [US12] Lister les contrôles requis ou inconnus, proposer suivi, arrêt et ouverture du détail avec fraîcheur explicite dans `crates/inser-agents-shell/src/session_panel.rs`.

**Sortie** — [Recette SC-012](quickstart.md#us12). Sur deux commits, deux tentatives et trois livraisons du même événement, zéro faux vert, une seule alerte pour l’échec répété et aucun suivi après arrêt.

<a id="us13"></a>

## Phase 5 · [US13 · Lire les discussions et les conflits](spec.md#us13) · P0

Dépend de [US11](spec.md#us11). [FR-013 et AC-13.1 à .3](spec.md#us13) · [Contrat](contracts/github.md#us13)

- [x] T066 [US13] Tester une seconde page indisponible, la fusionnabilité inconnue et un fil résolu à distance dans `crates/inser-core/src/session_panel.rs`.
- [x] T067 [US13] Associer chaque retour à son identité distante, sa version et son côté, ouvrir le fichier via l’action partagée si la cible est exacte dans `crates/inser-agents/src/review/links.rs`.
- [x] T068 [US13] Collecter les pages de revues, commentaires et conflits avec distinction entre absence réelle et réponse incomplète dans `crates/inser-core/src/session_panel.rs`.
- [ ] T069 [US13] Afficher les filtres, les conflits, les indicateurs de complétude et le lien vers la discussion originale dans `crates/inser-agents-shell/src/session_panel.rs`.

**Sortie** — [Recette SC-013](quickstart.md#us13). Sur quatre types de retours et deux pages, le compteur actif correspond aux demandes ouvertes. Aucun lien n’ouvre une ligne d’une autre révision.

<a id="us14"></a>

## Phase 6 · [US14 · Préparer et vérifier une correction depuis la PR](spec.md#us14) · P0

Dépend de [US12](spec.md#us12) et [US13](spec.md#us13). [FR-014 et AC-14.1 à .3](spec.md#us14) · [Contrat](contracts/github.md#us14)

- [x] T070 [US14] Vérifier le retrait des journaux, les citations externes, la tête remplacée et le comptage des envois dans `crates/inser-agents/src/compose/drafts.rs`.
- [ ] T071 [US14] Préparer une sélection versionnée vers le fil choisi, associer la correction à la PR et distinguer validation locale et nouvelle CI dans `crates/inser-agents/src/review/actions.rs`.
- [ ] T072 [US14] Préremplir un nouveau fil sur la bonne copie à la demande sans publier ni exécuter tant que l’utilisateur n’a pas confirmé dans `crates/inser-agents-shell/src/quick_start.rs`.
- [ ] T073 [US14] Ajouter les cases de sélection, l’aperçu « Préparer une correction » et la comparaison avant et après correction dans `crates/inser-agents-shell/src/session_panel.rs`.

**Sortie** — [Recette SC-014](quickstart.md#us14). Une sélection de deux éléments sur trois devient un seul brouillon puis un seul tour après validation. Sans autre accord, zéro commentaire, push, résolution ou fusion.

<a id="us15"></a>

## Phase 7 · [US15 · Publier un brouillon et compléter la PR](spec.md#us15) · P1

Dépend de [US11](spec.md#us11). [FR-015 et AC-15.1 à .3](spec.md#us15) · [Contrat](contracts/github.md#us15)

- [x] T074 [US15] Simuler les retours brouillon, comparaison, échec après push et concurrence sur une branche existante dans `crates/inser-agents/src/review/actions.rs`.
- [ ] T075 [US15] Décomposer l’aperçu et les reçus, rendre la reprise limitée à l’étape manquante et vérifier les capacités d’écriture dans `crates/inser-agents/src/review/copy.rs`.
- [ ] T076 [US15] Compléter la lecture du reçu par la recherche de PR existante et le contrôle de l’avance sans réécriture avant toute mise à jour dans `crates/inser-core/src/session_panel.rs`.
- [ ] T077 [US15] Séparer création, mise à jour sans réécriture et passage à prêt, confirmer chaque effet public dans `crates/inser-agents-shell/src/session_panel.rs`.

**Sortie** — [Recette SC-015](quickstart.md#us15). Sur une publication interrompue entre push et création, le résultat final contient une branche, un commit initial et une seule PR vérifiée, toujours en brouillon avant accord.

<a id="us16"></a>

## Phase 8 · [US16 · Publier une revue et traiter une discussion](spec.md#us16) · P1

Dépend de [US13](spec.md#us13). [FR-016 et AC-16.1 à .3](spec.md#us16) · [Contrat](contracts/github.md#us16)

- [x] T078 [US16] Tester droits, auteur de PR, version ancienne, publication partielle et perte de la réponse dans `crates/inser-core/src/session_panel.rs`.
- [x] T079 [US16] Isoler le brouillon public, revalider la révision et rapprocher chaque reçu de la revue ou de la discussion distante dans `crates/inser-agents/src/review/actions.rs`.
- [x] T080 [US16] Implémenter les commandes distantes de revue, réponse et résolution autorisées avec une lecture de contrôle par effet dans `crates/inser-core/src/session_panel.rs`.
- [x] T081 [US16] Rendre visibles la destination publique, les trois verdicts, la réponse et la résolution ou réouverture séparée dans `crates/inser-agents-shell/src/session_panel.rs`.

**Sortie** — [Recette SC-016](quickstart.md#us16). Pour les trois verdicts commentaire, approbation et changements demandés, les seuls contenus visibles à distance sont ceux de l’aperçu confirmé. Une résolution n’altère aucun autre fil.

<a id="us17"></a>

## Phase 9 · [US17 · Fusionner en squash sur une tête vérifiée](spec.md#us17) · P1

Dépend de [US12](spec.md#us12) et [US13](spec.md#us13). [FR-017 et AC-17.1 à .3](spec.md#us17) · [Contrat](contracts/github.md#us17)

- [x] T082 [US17] Tester tête concurrente, règles inconnues, squash interdit, mise en file et réponse perdue après succès dans `crates/inser-core/src/session_panel.rs`.
- [x] T083 [US17] Introduire une intention de squash liée à la révision attendue, revalider les préconditions et rapprocher le résultat de la forge dans `crates/inser-agents/src/review/actions.rs`.
- [x] T084 [US17] Gérer séparément fusion conditionnelle en squash et inscription à une file obligatoire avec résultat différé dans `crates/inser-core/src/session_panel.rs`.
- [x] T085 [US17] Distinguer « Appliquer au projet » et « Fusionner sur GitHub », montrer le message, la file et le reçu final dans `crates/inser-agents-shell/src/session_panel.rs`.

**Sortie** — [Recette SC-017](quickstart.md#us17). Une PR de trois commits admissible aboutit à un seul commit sur la cible. Les cas périmé, interdit, en attente ou inconnu n’affichent jamais « fusionnée ».

<a id="us18"></a>

## Phase 10 · [US18 · Gérer une pile de PR dépendantes](spec.md#us18) · P2

Dépend de [US15](spec.md#us15) et [US17](spec.md#us17). [FR-018 et AC-18.1 à .3](spec.md#us18) · [Contrat](contracts/github.md#us18)

- [x] T086 [US18] Vérifier une pile de trois éléments, un fork, une boucle, une base renommée et un parent déjà fusionné dans `crates/inser-agents/src/review/links.rs`.
- [x] T087 [US18] Résoudre les relations confirmées ou déduites, recalculer la chaîne après chaque reçu et refuser les mises à jour ambiguës dans `crates/inser-core/src/session_panel.rs`.
- [x] T088 [US18] Séquencer la création de couche ou le changement de cible validé et interrompre la suite à la première divergence constatée dans `crates/inser-agents/src/review/actions.rs`.
- [x] T089 [US18] Afficher les couches, proposer une création enfant et guider la confirmation de chaque changement de base ou squash dans `crates/inser-agents-shell/src/session_panel.rs`.

**Sortie** — [Recette SC-018](quickstart.md#us18). Sur une pile de trois PR dont la première est bloquée, zéro fusion aval. Après son traitement, la deuxième est revalidée avec sa nouvelle base et la troisième reste indépendante de cet accord.

## Phase 11 · Vérification croisée

- [ ] T090 [P] Créer le scénario `e2e/3-difficile/D33-revue-github.yaml` couvrant une PR du worktree, un échec choisi, une discussion puis le brouillon de correction sans publication.
- [ ] T091 Vérifier le mode sans compte GitHub, les réponses incomplètes et le lien publié de l’ancienne fiche dans `crates/inser-agents-shell/src/session_panel.rs`.
- [ ] T092 Exécuter les vérifications de [quickstart.md](quickstart.md), consigner capacités, résultats observés, captures expurgées et limites par US. Vérifier la [définition de fini](../checklists/requirements.md) avant de cocher.

## Ordre et parallélisme

Les numéros de phase facilitent le suivi. L’ordre impératif suit les dépendances de chaque US. Les phases indépendantes peuvent avancer après le socle quand elles ne modifient pas les mêmes fichiers. T090 peut être préparée en parallèle de T091. Les actions à effet externe se vérifient sur doubles ou dans un environnement de recette autorisé.

<a id="preuves"></a>

## Preuves du 18 décembre 2026

Les familles de tests indiquées ont sélectionné des tests réussis lors des trois passages de `INSER_HARNESS=mock cargo test --workspace --locked --no-fail-fast` sur l’arbre de `01bebbe`. Les preuves sur double ne valent pas une recette avec fournisseur ou forge réels. Les contrôles sur Kernel 0.6.1 en français et 0.6.8 en anglais utilisent des moteurs d’agent locaux de test.

| Tâches | Repères dans les tests | Portée |
| --- | --- | --- |
| T058 à T059 | `pr_link::` | Identification et refus d’une liaison ambiguë sur double. |
| T062 à T063 | `pr_ci::` | Suivi et réponses tardives sur double. |
| T066 à T068 | `pr_discussions::`, `review::links` | Collecte et navigation des discussions. |
| T070 | `drafts::correction`, `correction_deux_sur_trois_un_brouillon_un_envoi`, `correction_un_seul_tour_par_la_file` | Tests des brouillons de correction. La sécurité de la révision à l’envoi reste à établir. |
| T074 | `publication::` | Simulations des résultats de publication. Les envois réels ne sont pas couverts. |
| T078 à T081 | `pr_review::` | Brouillon public, révision, droits et reçus avec forge simulée. |
| T082 à T085 | `squash::` | Droits, tête et file sur doubles. Aucune fusion réelle confirmée. La file obligatoire est uniquement simulée. |
| T086 à T089 | `pr_stack::` | Relations, révision des couches et confirmations sur double. Écritures de pile uniquement simulées. |
