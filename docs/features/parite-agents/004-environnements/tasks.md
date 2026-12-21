# Tâches · Préparer et vérifier les environnements

[Plan](plan.md) · [Contrats](contracts/environnements.md) · [Recette](quickstart.md) · [Ordre des lots](../plan.md)

Une case cochée atteste la tâche du client dans les limites du [relevé de preuves](#preuves). Les critères de recette et la clôture du ticket restent distincts. Les chemins Rust sont des points d’intégration depuis la racine du dépôt. Les futurs scénarios et les livrables hors du client sont identifiés comme tels. Un chemin de contrat est relatif à ce lot.

## Phase 1 · Préparer la recette

- [ ] T093 [P] Préparer deux dossiers de même nom, deux serveurs, un tiers non géré et un refus de capture dans `crates/inser-agents/src/harness/mock/machine.rs`.

## Phase 2 · Établir le socle

- [ ] T094 Distinguer les capacités de plateforme pour processus, observation, rendu et acquisition sans activation implicite dans `crates/inser-core/src/backend/mod.rs`.
- [ ] T095 Lier chaque ressource au propriétaire et définir la fermeture attestée sans emprunter le dossier principal comme repli dans `crates/inser-agents/src/review/terminals.rs`.

La préparation des données peut avancer en parallèle avec T094. Vérifier le refus d’une capacité absente avant les parcours qui la requièrent. Commencer chaque US par son test en échec, terminer par les trois critères et le résultat mesurable indiqués.

<a id="us19"></a>

## Phase 3 · [US19 · Travailler sur plusieurs dépôts dans un seul fil](spec.md#us19) · P1

Livrable après le socle. [FR-019 et AC-19.1 à .3](spec.md#us19) · [Contrat](contracts/environnements.md#us19)

- [x] T096 [US19] Tester deux chemins identiques, une racine dupliquée, un dossier direct et un hôte incompatible dans `crates/inser-agents/src/store/tests/sessions.rs`.
- [x] T097 [US19] Valider les racines avec l’hôte, distinguer droits et isolation, préparer les paramètres de départ et indexer la revue par dépôt dans `crates/inser-agents/src/new_session.rs`.
- [x] T098 [US19] Négocier les dossiers supplémentaires et exiger l’identification effective de chaque racine dans les opérations de revue dans `crates/inser-agents/src/harness/contract.rs`.
- [ ] T099 [US19] Démontrer avec un hôte d’essai le rattachement des confirmations et publications à chaque dépôt dans `contracts/environnements.md`. Réduire les droits proposés si la preuve manque.
- [ ] T100 [US19] Ajouter la sélection des dossiers et relier le sélecteur de dépôt aux confirmations, au diff et à la PR dans `crates/inser-agents-shell/src/quick_start.rs`.

**Sortie** — [Recette SC-019](quickstart.md#us19). Deux dépôts avec le même chemin relatif produisent deux diffs distincts, deux décisions indépendantes et aucune écriture croisée. Un seul dépôt conserve son comportement actuel.

<a id="us20"></a>

## Phase 4 · [US20 · Automatiser les actions d’un projet](spec.md#us20) · P1

Livrable après le socle. [FR-020 et AC-20.1 à .3](spec.md#us20) · [Contrat](contracts/environnements.md#us20)

- [x] T101 [US20] Simuler deux racines, une définition modifiée, un arrêt lent et un échec entre préparation et lancement dans `crates/inser-core/src/backend/local_process.rs`.
- [x] T102 [US20] Suivre les actions et leur autorisation versionnée, rattacher les processus du backend à leur worktree et conserver le reçu de fin dans `crates/inser-agents/src/review/terminals.rs`.
- [x] T103 [US20] Valider les définitions et superviser démarrage, délai et arrêt des seuls processus détenus pour la copie concernée dans `crates/inser-core/src/backend/local_process.rs`.
- [x] T104 [US20] Afficher les définitions et les étapes, autoriser les déclencheurs choisis et proposer relance ciblée ou arrêt dans `crates/inser-agents-ui/src/review/task_terminal.rs`.

**Sortie** — [Recette SC-020](quickstart.md#us20). Deux créations simultanées et un événement répété donnent exactement deux préparations. Un échec sur A laisse B utilisable et une nouvelle définition demande un nouvel accord.

<a id="us21"></a>

## Phase 5 · [US21 · Libérer un worktree sans perdre son résultat](spec.md#us21) · P1

Livrable après le socle. [FR-021 et AC-21.1 à .3](spec.md#us21) · [Contrat](contracts/environnements.md#us21)

- [x] T105 [US21] Tester la fermeture des terminaux, un fichier apparu entre aperçu et action et une réponse perdue dans `crates/inser-agents/src/review/release_tests.rs`.
- [x] T106 [US21] Interroger les deux capacités de libération, exiger un contrôle côté hôte au moment de l’effet et relire le résultat dans `crates/inser-agents/src/review/actions.rs`.
- [x] T107 [US21] Typer aperçu et libération, vérifier la conservation d’un fichier nouveau en cas de course côté hôte dans `crates/inser-agents/src/harness/client.rs`.
- [x] T108 [US21] Séparer archive, libération et suppression, afficher les obstacles et le moyen de conserver la copie dans `crates/inser-agents-shell/src/session_menu.rs`.

**Sortie** — [Recette SC-021](quickstart.md#us21). Pour une copie propre, une copie modifiée et un dossier direct, seule la première est libérée après confirmation. L’archivage seul supprime zéro copie.

<a id="us22"></a>

## Phase 6 · [US22 · Retrouver les ports du bon worktree sur Mac](spec.md#us22) · P1

Livrable après le socle. [FR-022 et AC-22.1 à .3](spec.md#us22) · [Contrat](contracts/environnements.md#us22)

- [ ] T109 [US22] Ajouter des cas Mac et Windows pour descendant, IPv6, PID réutilisé, racine homonyme et accès refusé dans `crates/inser-core/src/session_panel.rs`.
- [x] T110 [US22] Compléter la collecte macOS et rapprocher identité du processus, dossier et écoute locale avec invalidation des observations anciennes dans `crates/inser-core/src/session_panel.rs`.
- [ ] T111 [US22] Lier les processus démarrés par Inser au relevé de ports, distinguer observation d’un tiers et propriété dans `crates/inser-agents/src/review/terminals.rs`.
- [x] T112 [US22] Rendre les liens vérifiés, l’adresse manuelle, le rafraîchissement et la provenance de chaque résultat dans `crates/inser-agents-shell/src/session_panel.rs`.

**Sortie** — [Recette SC-022](quickstart.md#us22). Deux worktrees actifs puis une réutilisation de port ne produisent aucune ouverture croisée. Un serveur tiers hors de ces dossiers n’est jamais arrêté.

<a id="us23"></a>

## Phase 7 · [US23 · Naviguer dans un aperçu de session](spec.md#us23) · P1

Dépend de [US22](spec.md#us22). [FR-023 et AC-23.1 à .3](spec.md#us23) · [Contrat](contracts/environnements.md#us23)

- [x] T113 [US23] Vérifier le cycle d’un onglet, la séparation entre sessions et la fermeture du rendu sans arrêt du serveur dans `crates/inser-agents/src/review/tabs.rs`.
- [x] T114 [US23] Définir les capacités et le cycle d’un processus de rendu local isolé, avec état dégradé et abandon des images obsolètes dans `crates/inser-core/src/backend/mod.rs`.
- [x] T115 [US23] Isoler le profil par session et gérer changement de taille, mise au premier plan, perte et reprise du processus de rendu dans `crates/inser-agents/src/review/tabs.rs`.
- [ ] T116 [US23] Prototyper la surface hors processus définie dans `contracts/environnements.md`. Valider focus, saisie, défilement, isolation et fermeture avant de retenir un moteur, documenter son coût et sa distribution dans `research.md`.
- [x] T117 [US23] Relier l’outil d’aperçu à une surface GPUI interactive, ses commandes de navigation, son statut et son repli externe dans `crates/inser-agents-ui/src/review/new_tab.rs`.

**Sortie** — [Recette SC-023](quickstart.md#us23). Deux onglets reproduisent une navigation et une saisie indépendantes. La fermeture de A ne coupe ni B ni son serveur. Un lien externe seul échoue à cette recette.

<a id="us24"></a>

## Phase 8 · [US24 · Joindre un élément web et son diagnostic](spec.md#us24) · P1

Dépend de [US23](spec.md#us23) et [US07](../002-contexte-revue/spec.md#us07). [FR-024 et AC-24.1 à .3](spec.md#us24) · [Contrat](contracts/environnements.md#us24)

- [x] T118 [US24] Tester une navigation concurrente, des valeurs masquées, un clip interrompu et un format refusé par le moteur dans `crates/inser-agents/src/compose/attachments.rs`.
- [x] T119 [US24] Associer à la navigation courante une capture, la cible, la taille et les extraits retenus, limiter la durée et les données collectées dans `crates/inser-agents/src/review/tabs.rs`.
- [x] T120 [US24] Rattacher les diagnostics à la bonne navigation, borner la prise vidéo et filtrer les données avant toute conservation dans `crates/inser-core/src/backend/mod.rs`.
- [ ] T121 [US24] Proposer annotation, sélection des erreurs, prévisualisation et retrait avec alternative image et texte en cas de format non admis dans `crates/inser-agents-ui/src/thread/attachments.rs`.

**Sortie** — [Recette SC-024](quickstart.md#us24). Une faute visuelle et une erreur réseau sont reproduites à partir du brouillon. Une donnée marquée privée, une requête non choisie et un clip retiré n’apparaissent jamais dans l’envoi.

<a id="us25"></a>

## Phase 9 · [US25 · Capturer une fenêtre d’application native](spec.md#us25) · P1

Livrable après le socle. [FR-025 et AC-25.1 à .3](spec.md#us25) · [Contrat](contracts/environnements.md#us25)

- [x] T122 [US25] Tester deux fenêtres homonymes, une cible disparue, un masque irréversible et l’annulation dans `crates/inser-agents/src/thread/images.rs`.
- [x] T123 [US25] Décrire et exposer le sélecteur de capture autorisé par le système, invalider une cible périmée et nettoyer les temporaires dans `crates/inser-core/src/backend/mod.rs`.
- [x] T124 [US25] Créer la pièce depuis la seule image traitée et garantir le nettoyage de l’original à la fermeture ou l’annulation dans `crates/inser-agents/src/compose/attachments.rs`.
- [x] T125 [US25] Afficher le recadrage, les masques, la cible du brouillon et la solution d’ajout manuel dans `crates/inser-agents-ui/src/thread/images.rs`.

**Sortie** — [Recette SC-025](quickstart.md#us25). Sur deux fenêtres homonymes, une seule image du bon contenu est attachée. Le refus et l’annulation produisent zéro pièce et zéro capture de secours.

<a id="us26"></a>

## Phase 10 · [US26 · Vérifier sur simulateur iOS ou émulateur Android](spec.md#us26) · P2

Dépend de [US25](spec.md#us25). [FR-026 et AC-26.1 à .3](spec.md#us26) · [Contrat](contracts/environnements.md#us26)

- [ ] T126 [US26] Simuler deux demandeurs d’un même appareil, des outils absents et une réservation interrompue dans `crates/inser-core/src/backend/mod.rs`.
- [ ] T127 [US26] Négocier séparément les adaptateurs iOS et Android, relever l’état réel et borner les droits à la cible choisie dans `crates/inser-core/src/backend/mod.rs`.
- [ ] T128 [US26] Maintenir la réservation et la provenance de l’appareil au changement de session et lors d’une reconnexion dans `crates/inser-agents/src/review/tabs.rs`.
- [ ] T129 [US26] Livrer les adaptateurs iOS et Android de `contracts/environnements.md` et exécuter une réservation concurrente sur simulateur et émulateur disponibles, sans emprunter le pilote de test de l’application.
- [ ] T130 [US26] Présenter le choix d’appareil, la réservation, la capture qualifiée et la libération ciblée dans `crates/inser-agents-ui/src/review/new_tab.rs`.

**Sortie** — [Recette SC-026](quickstart.md#us26). Deux sessions concurrentes ne possèdent jamais simultanément la même cible exclusive. La preuve iOS et la preuve Android restent distinguables et le simulateur déjà lancé par l’utilisateur reste actif.

## Phase 11 · Vérification croisée

- [ ] T131 [P] Créer le scénario `e2e/3-difficile/D34-deux-environnements.yaml` couvrant deux actions sur deux copies, l’ouverture du bon serveur et le nettoyage bloqué après mutation.
- [ ] T132 Couvrir les courses à la fermeture avec onglet, terminal et réservation encore actifs dans `crates/inser-agents/src/review/release_tests.rs`.
- [ ] T133 Exécuter les vérifications de [quickstart.md](quickstart.md), consigner capacités, résultats observés, captures expurgées et limites par US. Vérifier la [définition de fini](../checklists/requirements.md) avant de cocher.

## Ordre et parallélisme

Les numéros de phase facilitent le suivi. L’ordre impératif suit les dépendances de chaque US. Les phases indépendantes peuvent avancer après le socle quand elles ne modifient pas les mêmes fichiers. T131 peut être préparée en parallèle de T132. Les actions à effet externe se vérifient sur doubles ou dans un environnement de recette autorisé.

<a id="preuves"></a>

## Preuves du 18 décembre 2026

Les familles de tests indiquées ont sélectionné des tests réussis lors des trois passages de `INSER_HARNESS=mock cargo test --workspace --locked --no-fail-fast` sur l’arbre de `01bebbe`. Les preuves sur double ne valent pas une recette avec fournisseur ou forge réels. Les contrôles sur Kernel 0.6.1 en français et 0.6.8 en anglais utilisent des moteurs d’agent locaux de test.

| Tâches | Repères dans les tests | Portée |
| --- | --- | --- |
| T096 à T098 | `new_session::roots`, `quick_start::roots` | Choix des racines et refus locaux. La validation d’intégration de l’hôte est séparée. T100 reste ouverte. Le client refuse le départ avec deux dossiers. Le lien avec les confirmations, le diff et la PR reste à établir. |
| T101 à T104 | `review::terminals::project_actions`, `backend::local_process::project_actions`, `project_actions_panel::tests` | Actions approuvées et démarrage par la copie. Correctif dans d2875bd. Interruption instrumentée avant le déclencheur et reprise explicite sur les deux Kernel dans d650a37. |
| T105 à T108 | `review::release_tests`, `release_le_menu_separe`, `release_un_obstacle_retire_la_confirmation` | Contrôles de l’aperçu et du reçu sur double. Sur double sans annonce, aucun appel de libération. Aucune conclusion sur la conservation physique par un Kernel réel. |
| T110, T112 | `review::terminals::servers`, `session_panel::servers::tests` | Affichage du relevé et adresse manuelle sur Mac. Le rattachement de tous les processus aux actions reste ouvert. |
| T113 à T115, T117 | `review::tabs`, `backend::preview`, `review::preview::tests::us23` | Cadrage à 200 % avec Chrome 157 explicite dans d650a37 et 109c94f. Séparation des sessions dans 1609e26. Après changement du PID du serveur et réouverture de la fiche, l’ancien onglet peut se figer de nouveau, comme sur le témoin 109c94f. |
| T118 à T120 | `backend::preview`, `proof::` | Capture masquée, cible et diagnostics sur Chrome 157, relus dans 1609e26. Le clip joint reste à prouver. |
| T122 à T125 | `window_capture::`, `thread::images::capture` | Choix de fenêtre et traitement des images sur double. |
