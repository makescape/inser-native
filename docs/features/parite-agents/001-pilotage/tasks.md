# Tâches · Piloter un tour et reprendre le fil

[Plan](plan.md) · [Contrats](contracts/pilotage.md) · [Recette](quickstart.md) · [Ordre des lots](../plan.md)

Une case cochée atteste la tâche du client dans les limites du [relevé de preuves](#preuves). Les critères de recette et la clôture du ticket restent distincts. Les chemins Rust sont des points d’intégration depuis la racine du dépôt. Les futurs scénarios et les livrables hors du client sont identifiés comme tels. Un chemin de contrat est relatif à ce lot.

## Phase 1 · Préparer la recette

- [x] T001 [P] Préparer les réponses de guidage, proposition, compactage et édition, avec un tour 7 remplacé par le 8 dans `crates/inser-agents/src/harness/mock/fixtures.rs`.

## Phase 2 · Établir le socle

- [x] T002 Distinguer méthodes, protocoles et moteurs admissibles, puis invalider cette découverte au changement d’hôte dans `crates/inser-agents/src/harness/contract.rs`.
- [ ] T003 Conserver la capacité inconnue pendant la reconnexion et réconcilier file, journal et mode avant de reprendre les commandes dans `crates/inser-agents/src/store/connect.rs`.

La préparation des données peut avancer en parallèle avec T002. Vérifier le refus d’une capacité absente avant les parcours qui la requièrent. Commencer chaque US par son test en échec, terminer par les trois critères et le résultat mesurable indiqués.

<a id="us01"></a>

## Phase 3 · [US01 · Guider le tour en cours](spec.md#us01) · P0

Livrable après le socle. [FR-001 et AC-01.1 à .3](spec.md#us01) · [Contrat](contracts/pilotage.md#us01)

- [x] T004 [US01] Tester le changement de tour, les six réponses possibles, le double clic et la coupure après admission dans `crates/inser-agents/src/store/tests/queue_recovery.rs`.
- [x] T005 [US01] Ajouter le chemin de guidage distinct de l’interruption, conserver l’intention jusqu’à réconciliation et décoder la capacité dans `crates/inser-agents/src/store/queue.rs`.
- [x] T006 [US01] Encoder le tour attendu et décoder tous les résultats de guidage, sans réutiliser l’envoi normal dans `crates/inser-agents/src/harness/client.rs`.
- [x] T007 [US01] Exposer les trois actions dans la file et le compositeur, rendre le motif d’indisponibilité et le retour au brouillon accessibles au clavier dans `crates/inser-agents-ui/src/thread/queue_tray.rs`.

**Sortie** — [Recette SC-001](quickstart.md#us01). Sur un tour pilotable et un tour non pilotable, une seule injection est reçue, aucun arrêt et aucun départ supplémentaire ne sont observés.

<a id="us02"></a>

## Phase 4 · [US02 · Décider sur la version exacte du plan](spec.md#us02) · P0

Livrable après le socle. [FR-002 et AC-02.1 à .3](spec.md#us02) · [Contrat](contracts/pilotage.md#us02)

- [x] T008 [US02] Vérifier les décisions concurrentes, la version remplacée et la limite de note en octets UTF-8 dans `crates/inser-agents/src/store/tests/turns.rs`.
- [x] T009 [US02] Indexer la demande par tâche et proposition, invalider une version dépassée et relire le journal sur réponse perdue dans `crates/inser-agents/src/store/approvals.rs`.
- [x] T010 [US02] Typer les deux variantes exclusives de décision et la proposition entrante, contrôler aussi le caractère nul de la note dans `crates/inser-agents/src/harness/contract.rs`.
- [x] T011 [US02] Afficher le plan, son effet sur les permissions et la note de révision dans une carte synchronisée entre les vues dans `crates/inser-agents-ui/src/thread/timeline.rs`.

**Sortie** — [Recette SC-002](quickstart.md#us02). Deux décisions concurrentes sur une proposition produisent au plus une suite. Une révision conserve le mode Plan dans tous les cas de recette.

<a id="us03"></a>

## Phase 5 · [US03 · Réduire le contexte à la demande](spec.md#us03) · P0

Livrable après le socle. [FR-003 et AC-03.1 à .3](spec.md#us03) · [Contrat](contracts/pilotage.md#us03)

- [x] T012 [US03] Tester la comparaison de mesures de même nature, la valeur inconnue et la conservation du brouillon dans `crates/inser-agents/src/thread/context_usage.rs`.
- [x] T013 [US03] Sérialiser la demande au repos, relire les événements et dater séparément les deux échantillons de contexte dans `crates/inser-agents/src/store/sessions.rs`.
- [x] T014 [US03] Raccorder le compactage au repos, traiter sa réponse vide et invalider les mesures précédentes sans vider le transcript dans `crates/inser-agents/src/harness/client.rs`.
- [x] T015 [US03] Ajouter l’action, son état en cours, la différence mesurable et le cas où le résultat reste inconnu dans `crates/inser-agents-ui/src/thread/context_chip.rs`.

**Sortie** — [Recette SC-003](quickstart.md#us03). Sur trois essais avec mesure, sans mesure et en échec, les trois brouillons sont identiques avant et après. Le gain chiffré n’apparaît que pour des mesures comparables.

<a id="us04"></a>

## Phase 6 · [US04 · Prévisualiser un relais entre moteurs ou comptes](spec.md#us04) · P1

Livrable après le socle. [FR-004 et AC-04.1 à .3](spec.md#us04) · [Contrat](contracts/pilotage.md#us04)

- [x] T016 [US04] Couvrir un quota, une cible modifiée, une file enrichie et le refus sans fuite de contexte dans `crates/inser-agents/src/store/tests/relay.rs`.
- [x] T017 [US04] Lier l’empreinte de l’aperçu au choix de moteur, aux messages et au relais manuel, attendre la preuve du changement dans `crates/inser-agents/src/store/engine.rs`.
- [x] T018 [US04] Faire confirmer les omissions et la portée de la file au moment du relais de quota, sans prétendre connaître la mémoire opaque du fournisseur dans `crates/inser-agents/src/store/relay.rs`.
- [ ] T019 [US04] Définir avec l’hôte le manifeste de transfert et la validité de sa version dans `contracts/pilotage.md`. Ne publier la garantie de contexte exact qu’après vérification sur un compte de test autorisé.
- [x] T020 [US04] Afficher destination et omissions, permettre l’annulation ou la création d’un fil avec un résumé relu dans `crates/inser-agents-ui/src/thread/model_picker.rs`.

**Sortie** — [Recette SC-004](quickstart.md#us04). Pour un changement de compte, un changement de moteur et un refus après quota, le destinataire observé correspond à celui confirmé ou aucun envoi ne part.

<a id="us05"></a>

## Phase 7 · [US05 · Annuler et rétablir un tour](spec.md#us05) · P1

Livrable après le socle. [FR-005 et AC-05.1 à .3](spec.md#us05) · [Contrat](contracts/pilotage.md#us05)

- [x] T021 [US05] Vérifier le brouillon occupé, le rétablissement périmé et la perte d’accusé sur une suite de trois tours dans `crates/inser-agents/src/store/tests/turns.rs`.
- [x] T022 [US05] Associer la commande au sommet observé de l’historique et suspendre les autres mutations pendant la relecture dans `crates/inser-agents/src/store/sessions.rs`.
- [x] T023 [US05] Lier les méthodes d’édition au tour récupéré, démontrer l’exclusivité côté hôte ou verrouiller la commande dans `crates/inser-agents/src/harness/client.rs`.
- [x] T024 [US05] Montrer l’effet sur le fil, la consigne récupérée et l’action de rétablissement tant qu’elle reste valide dans `crates/inser-agents-ui/src/thread/rows_view.rs`.

**Sortie** — [Recette SC-005](quickstart.md#us05). Un aller-retour annuler puis rétablir restitue le même ordre de messages et la même empreinte des fichiers, sans écraser le brouillon existant.

<a id="us06"></a>

## Phase 8 · [US06 · Modifier depuis un message choisi](spec.md#us06) · P1

Dépend de [US05](spec.md#us05). [FR-006 et AC-06.1 à .3](spec.md#us06) · [Contrat](contracts/pilotage.md#us06)

- [x] T025 [US06] Tester les deux choix avec fichiers non suivis, point absent et interruption entre copie et vérification dans `crates/inser-agents/src/review/actions.rs`.
- [x] T026 [US06] Décrire le point antérieur et les écarts, refuser une copie non vérifiable et associer la variante à la source dans `crates/inser-agents/src/review/copy.rs`.
- [x] T027 [US06] Vérifier la capacité de restaurer le préfixe et les fichiers choisis avant bifurcation, conserver la source si la variante est incomplète dans `crates/inser-agents/src/review/actions.rs`.
- [ ] T028 [US06] Vérifier en intégration les deux variantes de fichiers et la reprise du préfixe de fil décrites dans `contracts/pilotage.md`, puis traiter un stockage insuffisant sans modifier la source.
- [x] T029 [US06] Ajouter « Modifier depuis ici » et la comparaison avant confirmation, ouvrir uniquement le brouillon résultant dans `crates/inser-agents-ui/src/thread/rows_view.rs`.

**Sortie** — [Recette SC-006](quickstart.md#us06). Sur quatre messages et deux états de fichiers différents, chaque choix restitue le texte du deuxième message et le bon état de fichiers. La session initiale reste accessible.

## Phase 9 · Vérification croisée

- [ ] T030 [P] Créer le scénario `e2e/3-difficile/D31-pilotage-du-tour.yaml` couvrant un guidage, une décision de plan depuis deux fenêtres et une relance après perte de réponse.
- [ ] T031 Rejouer les parcours sans les nouveaux protocoles et préserver le fonctionnement de la file et du relais manuel dans `crates/inser-agents/src/store/tests/queue_recovery.rs`.
- [ ] T032 Exécuter les vérifications de [quickstart.md](quickstart.md), consigner capacités, résultats observés, captures expurgées et limites par US. Vérifier la [définition de fini](../checklists/requirements.md) avant de cocher.

## Ordre et parallélisme

Les numéros de phase facilitent le suivi. L’ordre impératif suit les dépendances de chaque US. Les phases indépendantes peuvent avancer après le socle quand elles ne modifient pas les mêmes fichiers. T030 peut être préparée en parallèle de T031. Les actions à effet externe se vérifient sur doubles ou dans un environnement de recette autorisé.

<a id="preuves"></a>

## Preuves du 18 décembre 2026

Les familles de tests indiquées ont sélectionné des tests réussis lors des trois passages de `INSER_HARNESS=mock cargo test --workspace --locked --no-fail-fast` sur l’arbre de `01bebbe`. Les preuves sur double ne valent pas une recette avec fournisseur ou forge réels. Les contrôles sur Kernel 0.6.1 en français et 0.6.8 en anglais utilisent des moteurs d’agent locaux de test.

| Tâches | Repères dans les tests | Portée |
| --- | --- | --- |
| T001 à T002 | `harness::mock::steering`, `queue_recovery::steer`, `store::tests::pilotage`, `harness::mock::compact`, `harness::mock::history`, `harness::mock::tests::plan_decision` | Réponses de guidage et réconciliation du tour après perte de liaison. T003 reste ouverte. La réconciliation du guidage ne prouve pas l’ordre de reprise des commandes et du mode. |
| T004 à T007 | `queue_recovery::steer`, `thread::queue_tray` | Guidage et commandes de la file. Le cas d’affichage après accusé a été repris dans 6aaf76b. |
| T008 à T011 | `turns::plan`, `decision_de_plan_deux_variantes`, `harness::mock::tests::plan_decision`, `thread::timeline::plan_card` | Proposition remplacée, décisions et note de révision sur double. |
| T012 à T015 | `compact::tests`, `context_chip` | États du compactage et mesures de contexte, y compris les valeurs absentes. |
| T016 à T018, T020 | `store::tests::relay`, `model_picker::relay_preview` | Aperçu et file. Relecture puis une seule confirmation en Plan, sur les deux Kernel avec annonce des modes sur double dans ee3320b. |
| T021 à T024 | `turns::edition`, `turn_edit` | Édition et reprise sur double. Le verrou client reste nécessaire faute d’exclusivité attestée. Sans exclusivité ou restauration garanties, le client refuse la commande et permet de récupérer le texte. |
| T025 à T027, T029 | `review::variant::tests`, `store::tests::turns::variante`, `thread::rows_view::variant` | Tests du choix des fichiers et des refus du client. L’intégration du préfixe par un hôte reste ouverte. Sans restauration garantie, seuls le refus et la récupération du texte sont établis. |
