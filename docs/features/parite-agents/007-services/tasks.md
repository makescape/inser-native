# Tâches · Continuer en arrière-plan et automatiser

[Plan](plan.md) · [Contrats](contracts/services.md) · [Recette](quickstart.md) · [Ordre des lots](../plan.md)

Une case cochée atteste la tâche du client dans les limites du [relevé de preuves](#preuves). Les critères de recette et la clôture du ticket restent distincts. Les chemins Rust sont des points d’intégration depuis la racine du dépôt. Les futurs scénarios et les livrables hors du client sont identifiés comme tels. Un chemin de contrat est relatif à ce lot.

## Phase 1 · Préparer la recette

- [ ] T196 [P] Construire une horloge contrôlée et un service factice avec perte de reçu, doublons et changement de propriétaire dans `crates/inser-agents/src/harness/mock/machine.rs`.

## Phase 2 · Établir le socle

- [ ] T197 Décrire le cycle de vie par profil et la découverte des fonctionnalités de service indépendamment des anciennes méthodes dans `crates/inser-core/src/harness/mod.rs`.
- [ ] T198 Formaliser rattachement ou exécution locale, origine et portée des commandes, avec relecture avant toute mutation incertaine dans `crates/inser-core/src/harness/daemon.rs`.

La préparation des données peut avancer en parallèle avec T197. Vérifier le refus d’une capacité absente avant les parcours qui la requièrent. Commencer chaque US par son test en échec, terminer par les trois critères et le résultat mesurable indiqués.

<a id="us39"></a>

## Phase 3 · [US39 · Laisser un tour actif après avoir quitté Inser](spec.md#us39) · P2

Livrable après le socle. [FR-039 et AC-39.1 à .3](spec.md#us39) · [Contrat](contracts/services.md#us39)

- [x] T199 [US39] Tester la sortie liée à l’application, le détachement choisi, deux propriétaires concurrents et une panne après admission dans `crates/inser-core/src/harness/mod.rs`.
- [x] T200 [US39] Séparer supervision locale et durée de la fenêtre, négocier le rattachement et réconcilier la lecture du journal par profil dans `crates/inser-core/src/harness/daemon.rs`.
- [ ] T201 [US39] Récupérer le curseur du journal et rattacher les intentions sans double envoi après une reconnexion dans `crates/inser-agents/src/store/connect.rs`.
- [x] T202 [US39] Livrer le propriétaire de profil persistant et la commande d’arrêt prévus dans `contracts/services.md`, vérifier le changement de version et l’exclusion entre deux propriétaires sur profil temporaire.
- [x] T203 [US39] Ajouter le choix de persistance, le statut de l’hôte, les travaux concernés et les commandes de rattachement et d’arrêt dans `crates/inser-agents-settings/src/pages/harness.rs`.

**Sortie** — [Recette SC-039](quickstart.md#us39). Deux fermetures et trois reconnexions sur un profil persistant conservent une seule exécution et une seule occurrence de chaque décision. Le profil ordinaire quitte sans laisser de service actif.

<a id="us40"></a>

## Phase 4 · [US40 · Programmer une tâche récurrente bornée](spec.md#us40) · P2

Dépend de [US39](spec.md#us39). [FR-040 et AC-40.1 à .3](spec.md#us40) · [Contrat](contracts/services.md#us40)

- [x] T204 [US40] Tester les transitions d’heure, l’arrêt prolongé, le chevauchement, le plafond et l’édition d’une règle suspendue dans `crates/inser-agents/src/settings/schedules.rs`.
- [ ] T205 [US40] Définir avec le service le registre durable des versions et occurrences, relire les admissions et exclure les anciennes méthodes retirées dans `crates/inser-core/src/harness/mod.rs`.
- [x] T206 [US40] Gérer les créneaux dans le fuseau choisi et le bilan de migration désactivée sans réactiver les anciens appels dans `crates/inser-agents/src/settings/schedules.rs`.
- [ ] T207 [US40] Implémenter dans le service la réservation durable des occurrences de `contracts/services.md`, le réveil et les quotas. Vérifier l’absence de départ sur une simple migration ou sur un profil lié à la fenêtre.
- [x] T208 [US40] Distinguer profil historique et nouveau contrat, proposer simulation, activation, historique par exécution, pause et archivage dans `crates/inser-agents-settings/src/pages/schedules.rs`.

**Sortie** — [Recette SC-040](quickstart.md#us40). Sur une semaine simulée incluant changement d’heure, arrêt et doublon, le journal explique chaque occurrence et n’admet jamais deux travaux pour le même créneau.

<a id="us41"></a>

## Phase 5 · [US41 · Déclencher un travail depuis un événement](spec.md#us41) · P2

Dépend de [US40](spec.md#us40). [FR-041 et AC-41.1 à .3](spec.md#us41) · [Contrat](contracts/services.md#us41)

- [x] T209 [US41] Tester événements répétés, invalides, expirés, circulaires et révocation entre préparation et admission dans `crates/inser-agents/src/settings/schedules.rs`.
- [x] T210 [US41] Spécifier les adaptateurs de source, l’identité stable de livraison, le filtre et la réconciliation des étapes bornées côté service dans `crates/inser-core/src/harness/mod.rs`.
- [x] T211 [US41] Prévisualiser les champs autorisés du déclencheur et distinguer un brouillon créé d’un travail effectivement admis dans `crates/inser-agents/src/settings/schedules.rs`.
- [ ] T212 [US41] Réaliser côté service les quatre adaptateurs GitHub, Linear, Slack et webhook de `contracts/services.md`. Vérifier chaque type sur événements synthétiques, sans envoi à un tiers.
- [x] T213 [US41] Ajouter un échantillon expurgé, la simulation du filtre, le choix brouillon ou exécution autorisée et le journal des décisions dans `crates/inser-agents-settings/src/pages/schedules.rs`.

**Sortie** — [Recette SC-041](quickstart.md#us41). Sur trois livraisons identiques et quatre événements non admissibles, une seule préparation est créée. En mode activé, chaque événement admis donne au plus une exécution et zéro boucle.

<a id="us42"></a>

## Phase 6 · [US42 · Exposer en lecture un serveur MCP d’Inser](spec.md#us42) · P2

Livrable après le socle. [FR-042 et AC-42.1 à .3](spec.md#us42) · [Contrat](contracts/services.md#us42)

- [x] T214 [US42] Tester le mode éteint, deux périmètres, la pagination après révocation et les métadonnées minimales dans `crates/inser-core/src/harness/mod.rs`.
- [x] T215 [US42] Décrire le serveur MCP local distinct du client, valider la portée à chaque lecture et tenir un journal expurgé dans `crates/inser-core/src/harness/daemon.rs`.
- [x] T216 [US42] Maintenir les autorisations du serveur d’Inser hors des réglages de serveurs consommés et les invalider par client dans `crates/inser-agents/src/settings/mcp.rs`.
- [x] T217 [US42] Valider les outils en lecture de `contracts/services.md` depuis un client MCP local isolé, y compris après révocation et sans démarrer le service persistant.
- [x] T218 [US42] Séparer « Outils connectés » de « Contrôler Inser », afficher les droits par client, les accès et la révocation dans `crates/inser-agents-settings/src/pages/mcp.rs`.

**Sortie** — [Recette SC-042](quickstart.md#us42). Deux clients limités à des projets disjoints ne voient aucune donnée croisée. Après révocation, toute nouvelle lecture du client concerné échoue, y compris avec un ancien curseur.

<a id="us43"></a>

## Phase 7 · [US43 · Créer, suivre et guider une session depuis MCP](spec.md#us43) · P2

Dépend de [US42](spec.md#us42) et [US01](../001-pilotage/spec.md#us01). [FR-043 et AC-43.1 à .3](spec.md#us43) · [Contrat](contracts/services.md#us43)

- [x] T219 [US43] Tester une demande dupliquée ou modifiée, une décision expirée et le décalage entre tour attendu et réel dans `crates/inser-agents/src/store/tests/queue_recovery.rs`.
- [x] T220 [US43] Relier chaque demande externe à sa portée, son contenu et sa décision locale, exposer le reçu sans contourner le chemin d’admission dans `crates/inser-agents/src/store/approvals.rs`.
- [x] T221 [US43] Raccorder les outils d’écriture MCP aux reçus et aux restrictions de chaque client sans exposer de méthode arbitraire dans `crates/inser-core/src/harness/mod.rs`.
- [x] T222 [US43] Qualifier les demandes externes par client et effet, proposer refus ou approbation ponctuelle et accès au suivi dans `crates/inser-agents-shell/src/board.rs`.

**Sortie** — [Recette SC-043](quickstart.md#us43). La répétition de trois demandes identiques n’admet qu’une création. Un client de lecture seule ne crée, ne guide et n’arrête aucune session.

## Phase 8 · Vérification croisée

- [ ] T223 [P] Créer le scénario `e2e/3-difficile/D37-service-et-declencheurs.yaml` couvrant un détachement, une reconnexion, une échéance dupliquée et le refus d’un accès externe révoqué.
- [ ] T224 Vérifier un profil neuf non persistant et la reprise sans double départ même après changement de génération dans `crates/inser-agents/src/store/tests/queue_recovery.rs`.
- [ ] T225 Exécuter les vérifications de [quickstart.md](quickstart.md), consigner capacités, résultats observés, captures expurgées et limites par US. Vérifier la [définition de fini](../checklists/requirements.md) avant de cocher.

## Ordre et parallélisme

Les numéros de phase facilitent le suivi. L’ordre impératif suit les dépendances de chaque US. Les phases indépendantes peuvent avancer après le socle quand elles ne modifient pas les mêmes fichiers. T223 peut être préparée en parallèle de T224. Les actions à effet externe se vérifient sur doubles ou dans un environnement de recette autorisé.

<a id="preuves"></a>

## Preuves du 18 décembre 2026

Les familles de tests indiquées ont sélectionné des tests réussis lors des trois passages de `INSER_HARNESS=mock cargo test --workspace --locked --no-fail-fast` sur l’arbre de `01bebbe`. Les preuves sur double ne valent pas une recette avec fournisseur ou forge réels. Les contrôles sur Kernel 0.6.1 en français et 0.6.8 en anglais utilisent des moteurs d’agent locaux de test.

| Tâches | Repères dans les tests | Portée |
| --- | --- | --- |
| T199 à T200, T202 à T203 | `harness::service::tests`, `a_persistent_kernel_profile` | Persistance, état et rattachement. Redémarrage via Réglages contrôlé avec les deux Kernel pour 1350968. La relève de génération reste distincte. |
| T204, T206, T208 | `harness::schedule`, `settings::schedules`, `pages::schedules::rules` | Créneaux et avertissement sans contrat sur double. Aucun lancement planifié réel revendiqué. Hors double, seule la simulation locale est disponible, sans activation. |
| T209 à T211, T213 | `harness::triggers`, `settings::schedules::triggers`, `pages::schedules::triggers` | Simulation, filtrage et brouillon de déclencheur. Connecteurs réels hors de cette preuve. Hors double, le panneau des déclencheurs est absent. |
| T214 à T218 | `control_mcp`, `settings::mcp::control`, `pages::mcp::control`, `page_avec_section_controler_inser` | Lecture par un client local et refus après révocation revérifiés dans ee3320b. |
| T219 à T222 | `external_requests`, `board::control_mcp` | Approbation locale et refus MCP relus en français et anglais sur les deux Kernel dans ee3320b. L’arrêt ciblé reste à établir. |
