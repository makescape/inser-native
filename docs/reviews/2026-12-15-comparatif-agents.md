# Inser face à T3 Code, Synara et Paradev

Revue du 15 décembre 2026 · mode Agents et liens avec Editor

**La priorité produit est de pouvoir terminer une revue dans Inser.** Une fois la pull request
(PR) ouverte, un test en échec ou une demande de correction oblige encore le développeur à
reconstituer le contexte. Les trois produits étudiés relient déjà la PR, les contrôles
d’intégration continue (CI) et la conversation.

**Le premier gain réalisable avec le Kernel actuel est de guider l’agent pendant son travail.**
Le paquet testé annonce cette capacité pour Codex et Claude. Dans Inser, « Envoyer maintenant »
arrête le tour. Je garderais cette commande et ajouterais « Guider ce tour ».

### Ce que je reprendrais de chaque produit

- **T3 Code** — [Joindre directement][t8] une sélection de code, un autre fil ou un extrait
  du terminal. L’utilisateur peut inspecter et retirer chaque référence avant l’envoi.
- **Synara** — [Réunir dans une boîte de réception][s38] les décisions, résultats à vérifier
  et tâches dues. Le Board et le sélecteur d’Inser fournissent déjà une partie de ces données.
- **Paradev** — [Préparer et lancer le projet][p89] dans chaque worktree, puis [retrouver son
  serveur][p30]. Deux sessions du même projet doivent pouvoir être testées simultanément.

Les [six fonctions déjà prévues par Orcharness](#ce-quon-peut-déjà-brancher-sur-orcharness) et
l’[ordre de livraison proposé](#ordre-de-livraison-proposé) suivent les 29 parcours comparés.

## Périmètre et lecture

- **Chez nous** — [Inser 0.1.3](../../Cargo.toml#L10-L14), branche `feat/templates-ui`
  sur `e3b841b`, avec les changements locaux de la palette, du sélecteur, de la fiche et
  des images. La dernière [version publique](https://github.com/makescape/inser-releases/releases)
  relevée est `0.1.2+147e431`. La [recette bêta](2026-12-15-mvp.md) précise ce qu’il reste à valider.
- **Références** — [T3 Code 0.1.16](https://github.com/pingdotgg/t3code/releases/tag/v0.1.16),
  [Synara 2.3.0](https://www.trysynara.com/changelog) et
  [Paradev Desktop 2.0.16](https://github.com/ParadevAI/Paradev/releases/tag/desktop-v2.0.16).
  Les liens du tableau renvoient à leurs guides officiels actuels. Ces guides peuvent devancer
  une version distribuée. Les clients concurrents n’ont pas été exécutés.
- **Critère** — le développeur doit pouvoir accomplir l’action depuis le produit.
  Une commande saisie à la main dans le terminal ou une possibilité offerte uniquement par un
  outil externe ne vaut pas une intégration. « Manque » signifie qu’aucun parcours équivalent
  n’a été trouvé dans le client étudié. « Option » dépend du moteur ou d’un réglage expérimental.
  Une case concurrente décrit le parcours documenté le plus proche.

## 1. Démarrer, guider et reprendre

| Parcours | Inser natif aujourd’hui | T3 Code | Synara | Paradev |
|---|---|---|---|---|
| Choisir un moteur | **Présent.** Le Kernel neuf liste Codex, Claude, Grok, OpenCode et OpenRouter. [Modèle, effort et compte](../../crates/inser-agents-ui/src/thread/model_picker.rs) suivant le moteur. | [Moteurs intégrés et agents ACP](https://t3.codes/docs) | [10 moteurs documentés][s8], dont Cursor, Pi et Droid | [CLI personnalisée][p36], intégration variable selon l’agent |
| Retrouver son historique existant | **Partiel.** [Sessions du profil Orcharness](../../crates/inser-agents/src/harness/client.rs#L357-L361) et [migration de préférences Tauri](../../crates/inser-migrate/src/lib.rs#L1-L17). Aucun import guidé des conversations CLI Codex ou Claude trouvé. | [Import de projets et conversations][t4] | [Par projet ou conversation][s43], avec relocalisation | [Import de worktrees][p9] et [reprise de sessions][p40] |
| Suivre plusieurs agents | **Présent.** [Quatre volets](../../crates/inser-agents/src/store/types.rs#L47), fenêtres détachées à onglets, [fiche personnalisable](../../crates/inser-agents/src/review/panel/sections.rs). La disposition des fenêtres secondaires se perd à la relance. | [Panneau adjacent et fenêtres détachées en Labs][t7] | [Vues divisées et onglets][s51] | [Restauration des fenêtres][p26] |
| Retrouver une décision | **Présent.** [Board, questions, autorisations](../../crates/inser-agents-shell/src/board.rs), sélecteur `⌘.`, palette `⌘K`, recherche dans les fils chargés, y compris les archives via `#`. | [Recherche, groupes et rappels][t7] | [Inbox, Kanban et récapitulatifs][s38] | [Activité, sons et badge du Dock][p42] selon le moteur |
| Préparer le travail avant une session | **Partiel.** [Le Board suit des sessions](../../crates/inser-agents-shell/src/board.rs#L210-L248). Il manque une liste de tâches avec échéances, report et délégation depuis un ticket. | [Issues Git, Linear, Jira][t11] | [Tâches datées, délégation à un chat][s38] | [Tâches natives, GitHub Issues, Linear][p43] |
| Donner du contexte | **Partiel.** Fichiers et images, mais [`@` insère le titre seul](../../crates/inser-agents/src/compose/mentions.rs#L1-L4). `⌘P` ouvre un fichier. Il manque la référence consultable à un fil, une plage, une sortie de terminal ou une PR. | [Références à des fils, modèles, PR, extraits][t8] | [Dossiers, citations, fils, capture de fenêtre][s44] | [Citation de réponse][p35] et [sélection de diff][p27] |
| Modifier une consigne en cours | **Manque.** La [file](../../crates/inser-agents/src/store/queue.rs#L1026-L1056) conserve les messages. [Envoyer maintenant](../../crates/inser-agents-ui/src/thread/queue_tray.rs#L103) arrête le tour actif. | [Guider ou mettre en file][t8] | [Guidage pour Claude, Codex et Pi][s8] | [Guidage ou file][p35] selon les capacités |
| Changer de moteur ou de compte | **Présent sous conditions.** [Changement au prochain envoi](../../crates/inser-agents/src/store/engine.rs#L1-L21), [relais après quota avec accord](../../crates/inser-agents/src/store/relay.rs). Il manque un aperçu de ce qui sera réellement transmis. | [Historique transféré dans une limite de taille][t14] | [Résumé et même worktree][s25] | [Nouvelle session, volume de contexte annoncé][p40] |
| Revenir sur un essai | **Partiel.** [Restaurer, annuler une restauration, dupliquer depuis un point de sauvegarde](../../crates/inser-agents/src/review/copy.rs#L15-L29), [chat latéral en Plan](../../crates/inser-agents/src/review/side.rs#L1-L8). Il manque « Modifier depuis ce message » avec le choix de garder ou de restaurer les fichiers. | [Réécrire depuis un message avec ou sans les fichiers][t8] | [Bifurquer depuis un tour précis][s24] | [Dupliquer ou passer le relais][p40] |
| Comprendre l’usage | **Présent.** [Coûts et tokens de 24 h à 90 j](../../crates/inser-agents/src/usage_summary.rs#L1-L80), quotas et [contexte mesuré ou estimé](../../crates/inser-agents/src/thread/context_usage.rs). | [Plusieurs hôtes, prix personnalisés][t55] | [Par fournisseur, modèle et projet][s41] | [Multi-compte et ressources machine][p48] |

## 2. Développer, vérifier et livrer

| Parcours | Inser natif aujourd’hui | T3 Code | Synara | Paradev |
|---|---|---|---|---|
| Éditer sur le bon dossier | **Présent.** [Editor](../../PRODUCT.md) regroupe dossiers locaux et SSH, LSP, Git, terminaux et comparaison si le fichier a changé. [Fichiers dans Agents](../../crates/inser-agents-ui/src/review/files_tab.rs#L1-L7) donne un aperçu. L’édition complète passe par Editor. | [Édition auprès du fil][t10] | [Édition, sauvegarde automatique, conflits][s53] | [Édition depuis le diff et comparaison][p28] |
| Travailler sur plusieurs dépôts dans un fil | **Partiel.** Editor gère plusieurs racines. [Une session Agents reçoit un seul dossier](../../crates/inser-agents/src/harness/contract.rs#L172-L202). Pas de sélection de plusieurs dépôts avec revue distincte pour chacun. | [Worktrees et PR par dépôt][t27] | [Dossiers supplémentaires selon le moteur][s52] | [Multi-dépôts dans les espaces cloud][p23] |
| Isoler puis préparer l’environnement | **Partiel.** [Worktree ou dossier](../../crates/inser-agents/src/new_session.rs#L39-L91) et [terminaux de session](../../crates/inser-agents/src/review/terminals.rs#L1-L13). Pas d’actions partagées de préparation, lancement, test et nettoyage trouvées. | [Actions du dépôt dans `t3.json`][t26] | [Scripts de préparation et copie de dépendances éligibles][s23] | [Scripts de création, exécution et fermeture][p89] |
| Vérifier le résultat web | **Manque sur Mac.** [Détection de ports réservée à Windows 64 bits](../../crates/inser-core/src/session_panel.rs#L249-L261). Ni navigateur de session ni sélection d’un élément à joindre au fil dans les [outils de revue](../../crates/inser-agents/src/review/home.rs#L13-L38). | [Aperçu, sélection d’éléments, annotations et enregistrement][t17] | [Serveurs suivis][s51], [captures, console et réseau][s27] | [Ports][p30], [navigateur, outils de développement et design][p31] |
| Tester une interface native | **Partiel.** [Images dans le fil](../../crates/inser-agents-ui/src/thread/images.rs). Le [pilote de test GPUI](../../e2e/README.md) sert au développement d’Inser. Il ne propose pas de choisir une fenêtre ou un simulateur depuis une tâche. | [Capture de fenêtre][t22], [simulateurs iOS et Android][t20] | [AppSnap][s44] et [simulateur iOS][s56] | [Pilotage d’applications avec un pilote séparé][p32] |
| Comprendre le diff | **Partiel.** [Base de la session au dernier point de sauvegarde](../../crates/inser-agents/src/harness/client.rs#L480-L484), état incomplet signalé, Git dans Editor. Manquent dans Agents le choix du dernier tour, d’une branche ou d’un commit et la comparaison côte à côte. | [Tour, fichiers locaux, branche, commits][t10] | [Dernier tour, comparaison avec une référence, auteur par ligne][s53] | [Diff unifié ou côte à côte, mode fichier par fichier][p27] |
| Faire plusieurs remarques | **Partiel.** [Une note indique fichier, ligne et côté avant/après](../../crates/inser-agents-ui/src/review/diff_note.rs#L54-L101). Les notes peuvent s’ajouter au texte du brouillon. Il manque la sélection de plages et la gestion indépendante des remarques. | [Lot de commentaires multi-fichiers][t10] | [Remarques sur lignes et citations][s44] | [Plage et côté du diff envoyés à l’agent][p44] |
| Créer une PR | **Option.** [Publier](../../crates/inser-agents-shell/src/session_panel.rs#L853-L893) peut créer un commit sur une nouvelle branche et demander une PR en brouillon. Publication et rebase sont désactivés sur un profil neuf. | [Création et gestion multi-forges][t11] | [Espace GitHub][s29] | [Depuis les changements][p27] |
| Traiter les retours et la CI | **Manque.** [La fiche lit cinq champs](../../crates/inser-core/src/session_panel.rs#L262-L316) sur la branche locale du projet. Elle peut aussi [afficher le lien publié](../../crates/inser-agents-shell/src/session_panel.rs#L1008-L1055). Aucun détail des tests, des conflits ou des discussions à résoudre. | [Surveillance et réveil du fil][t11] | [Commentaires, échecs et conflits joints au brouillon][s29] | [Retour vers l’agent existant ou nouvel espace depuis la PR][p44] |
| Valider et fusionner | **Manque dans la revue GitHub.** [Appliquer les changements au projet](../../crates/inser-agents/src/review/actions.rs) et fusionner une PR distante sont deux opérations différentes. | [Revue, fusion et piles de PR][t11] | [Revue, fusion et piles de PR][s29] | [Squash, autres modes de fusion et piles][p44] |

## 3. Orchestrer et continuer ailleurs

| Parcours | Inser natif aujourd’hui | T3 Code | Synara | Paradev |
|---|---|---|---|---|
| Déléguer des tâches | **Option.** [Sous-agents](../../crates/inser-agents-ui/src/review/agents_tab.rs), [travailleurs sur worktree](../../crates/inser-agents/src/store/mod.rs#L810-L852), [état et pause des prochains départs](../../crates/inser-agents/src/harness/client.rs#L363-L369). Distinguer travailleur autonome et sous-agent interne. | [Délégation par modèle, worktree ou machine][t13] | [Sous-agents][s48] et [coordination via Agent Gateway][s32] | [Coordination via la compétence d’orchestration][p22] |
| Comparer plusieurs solutions | **Partiel.** On peut ouvrir plusieurs sessions isolées et les juxtaposer. Il manque le départ groupé depuis une consigne et une base commune, puis la comparaison des résultats. | [Une consigne lance plusieurs modèles][t7] | [Tâches parallèles et coordination][s22] | [Même consigne répétée ou lancement par CLI][p11] |
| Poursuivre un objectif | **Option.** [Objectif, pause et reprise](../../crates/inser-agents/src/thread/goals.rs) avec `runtime.goal`. [Inspecteur des missions](../../crates/inser-agents-ui/src/review/mission_tab.rs) disponible selon capacités. Pas d’assemblage historique dans le Kernel testé. | [Objectifs dans le fil][t8] | [Objectifs persistants][s50], [Hubs avec mémoire et bibliothèque versionnée][s37] | [Travaux coordonnés à travers les terminaux][p22] |
| Programmer du travail | **Manque avec le Kernel fourni.** L’[écran historique](../../crates/inser-agents-settings/src/pages/schedules.rs#L1-L9) dépend d’une méthode retirée. Pas de déclenchement GitHub, Slack ou webhook identifié. | [Heures et webhooks][t25], [enchaînements en Labs][t28] | [Récurrence, historique, conditions d’arrêt][s30] | [Horaires et événements GitHub, Linear, Sentry, Slack…][p47] selon l’offre |
| Connecter des outils | **Partiel.** [Ajout, activation et test de serveurs MCP](../../crates/inser-agents/src/harness/client.rs#L552-L574). Il manque un catalogue guidé et la connexion interactive aux serveurs compatibles. | [Serveurs, réglages par projet et skills][t30] | [Catalogue et autorisation dans le navigateur][s45] | [Plugins][p51] et [skills][p49] |
| Piloter le produit depuis un autre agent | **Manque.** Le [client d’Inser](../../crates/inser-agents/src/harness/client.rs) pilote Orcharness. Il manque un serveur MCP d’Inser pour créer, suivre et guider ses sessions depuis une autre application. | [MCP externe][t49] et [CLI][t57] | [MCP externe limité aux projets autorisés][s33] | [MCP pour tâches, espaces, terminaux et hôtes][p50] |
| Quitter l’application et laisser tourner | **Manque.** Le [daemon s’arrête avec Inser](../../crates/inser-core/src/harness/mod.rs#L909-L923). Le journal et la file facilitent la reprise. Une fenêtre détachée fermée seule laisse la session active. | [Service en arrière-plan][t53] | [Serveur sans interface graphique][s28] | [Hôte persistant][p41] ou [espace cloud][p24] |
| Piloter les agents à distance | **Manque.** [SSH dans Editor](../../README.md#cas-du-daemon-bash) permet d’éditer à distance. Le client Agents ne se rattache pas à un hôte distant depuis le téléphone ou le Web. | [Web, SSH et appareils associés][t45], [notifications mobiles][t47] | [Alto et contrôle depuis un autre ordinateur, iPhone ou iPad en bêta][s39] | [Hôtes distants][p45], [iOS, iPadOS et Android][p46] |
| Partager les résultats | **Partiel.** [Images, dernière réponse et fichiers de la session](../../crates/inser-agents-shell/src/session_panel/dashboard.rs). Pas de bibliothèque partagée, de lien invité ni de document interactif produit par le fil. | [Visuels et MCP Apps][t21], [invités en Labs][t48] | [Visuels][s46], [bibliothèque Git][s37] et [Design avec Alto][s47] | [Pages versionnées, commentaires et partage][p33] |

## Ce qu’on peut déjà brancher sur Orcharness

J’ai interrogé `harness_status`, `harness_engines`, `server_methods` et `harness_flags` sur un
profil temporaire du [paquet Mac Apple Silicon épinglé](../../crates/inser-core/src/harness/package.rs#L127-L141).
Le Kernel `0.6.1+7ce6881` annonce 113 méthodes. Le tableau rapproche les méthodes annoncées du
[client Rust](../../crates/inser-agents/src/harness/client.rs) et du [statut qu’il décode](../../crates/inser-agents/src/harness/contract.rs#L711-L766).
Une méthode annoncée reste à tester avec chaque moteur éligible.

| Gain pour l’utilisateur | Point d’appui déjà livré dans le Kernel | Limite à traiter dans Inser |
|---|---|---|
| Corriger le tour actif | `harness_steer` (archive Orcharness `v0.6.1:rpc/src/session.rs#L130-L141`) avec `expectedTurn`. `steeringEngines` vaut `codex` et `claude`. | Réserver le guidage au tour observé. Si la réception est incertaine, conserver le texte et vérifier le fil avant de réessayer. |
| Approuver le plan exact ou demander une révision | `harness_plan_decide` (archive Orcharness `v0.6.1:rpc/src/session.rs#L159-L193`) et `planDecisionProtocol=1`. | Identifier le plan affiché. Demander l’accord avant de quitter Plan pour Auto. |
| Arrêter un seul sous-agent | `harness_interrupt_agent` (archive Orcharness `v0.6.1:rpc/src/session.rs#L273-L320`) et `agentInterruptProtocol=1`. | Différencier un enfant du tour et un travailleur qui possède sa propre session. |
| Corriger l’historique ou réduire le contexte | `harness_undo_turn`, `harness_redo_turn` et `harness_compact` (archive Orcharness `v0.6.1:rpc/src/methods.rs#L128-L134`). | Indiquer séparément l’effet sur le fil et sur les fichiers. Tester la reprise après une coupure. |
| Libérer un worktree | `harness_worktree_release_preview` et `harness_worktree_release` (archive Orcharness `v0.6.1:rpc/src/methods.rs#L124-L128`). | Montrer ce qui sera conservé ou supprimé. L’archivage d’un fil doit rester indépendant. |
| Comprendre les outils MCP disponibles | Statut par session, connexion, autorisation et prompts (archive Orcharness `v0.6.1:rpc/src/mcp.rs`). | Présenter les outils utilisables pour cette session et proposer de résoudre les connexions manquantes. |

**Deux pièges de périmètre.** Les options du Kernel (archive Orcharness `v0.6.1:kernel/core/src/flags.rs`)
`changes.publish`, `changes.rebase`, `runtime.goal` et `missions` sont désactivées sur ce profil,
même si `workersProtocol=1` est annoncé. Le contrat RPC (archive Orcharness `v0.6.1:rpc/src/lib.rs#L44-L60`)
a retiré l’ancienne planification, les budgets mutualisés, le repli de quota automatique et
l’assemblage historique des plans. Le client [masque ces pages selon les méthodes](../../crates/inser-agents/src/store/mod.rs#L789-L812).
Le relais manuel de quota et les commandes de suivi des travailleurs restent distincts.
Le Bash `0.2.0` livré dans la même archive annonce `workersProtocol=0` et ne déclare pas de guidage en cours de tour.

## Ordre de livraison proposé

| Priorité | Première version utile | Critère de réussite |
|---|---|---|
| Avant diffusion | Terminer la [recette 0.1.3](2026-12-15-mvp.md) sur compte autorisé et sur un second Mac. | Installation et mise à jour réelles, reprise du profil, un tour Codex réel et un retour arrière vérifiés. |
| 1 · Retour immédiat | Ajouter « Guider ce tour » à côté de la file et « Ajouter au message » depuis un fichier, le terminal ou le diff. | Corriger une consigne sans couper le travail. Joindre deux plages de fichiers différents et une erreur de test, retirer une note, relancer Inser et retrouver le brouillon intact. |
| 2 · Priorité produit | Une PR GitHub liée à la session, d’abord en lecture seule. Afficher tests en échec, conflits et discussions ouvertes. « Préparer une correction » rassemble uniquement les éléments choisis. | Une PR sur une branche différente du dossier principal reste liée au bon dépôt et au bon commit. Un nouveau commit invalide les anciens résultats. Aucun envoi, commentaire public ou push sans action explicite. |
| 3 · Vérification locale | Définir les actions de projet, suivre les processus et ports sur Mac, ouvrir le bon aperçu et joindre une capture. Conserver l’interface GPUI en utilisant d’abord un navigateur externe. | Deux worktrees lancés ensemble ouvrent chacun leur serveur. La capture indique la session et la page concernées. L’arrêt de l’un laisse l’autre accessible. |
| 4 · Différenciation | Envoyer une consigne à deux moteurs depuis la même révision, afficher côte à côte leurs tests, diff, durée et coût connu. | Un échec de démarrage laisse l’autre essai accessible. L’utilisateur peut appliquer une solution et conserver la seconde. Un coût inconnu reste inconnu. |
| 5 · Continuité | Import Codex et Claude, rappels, notifications système, service indépendant de la fenêtre puis automatisations et accès distant. | Retrouver la bonne session depuis une alerte, se reconnecter après fermeture sans redémarrer le tour et dédupliquer les événements reçus. |

**Positionnement.** Le point fort à exploiter est l’aller-retour entre un éditeur natif avec
LSP et SSH et une revue multi-session. Le test décisif serait de partir d’un échec de CI,
ouvrir les lignes concernées dans le bon worktree, guider l’agent et vérifier le correctif
depuis le même espace. La dictée [de T3 Code][t23], les [Mates de Synara][s36] et le
[cloud géré de Paradev][p24] répondent à d’autres besoins. Je les placerais après ce parcours.

## Vérifications effectuées

296 tests Rust ciblés réussis sur Mac Apple Silicon, dont 4 pour la fiche côté système, 176
pour le modèle Agents, 21 pour les composants de conversation et de revue et 95 pour la
palette, le Board, la fiche et les fenêtres. Les tests de vues utilisent un environnement
de test. `make check-kernel` a validé sur profil isolé l’écriture normale, l’accord, le refus,
un changement concurrent et l’arrêt. Les cinq sessions et les six tours ont été retrouvés
après redémarrage avec un moteur local déterministe. Ces essais n’ont sollicité aucun compte
fournisseur et n’ont créé aucune PR. Ils ne mesurent ni la performance ni la qualité visuelle
relative des applications.

```sh
cargo test --locked --offline -p inser-core --lib session_panel::tests --quiet
cargo test --locked --offline -p inser-agents --lib --quiet -- \
  review::actions::tests store::tests::engine store::tests::relay store::tests::missions \
  store::tests::goals store::tests::queue_recovery settings::schedules::tests store::tests::view
INSER_HARNESS=mock cargo test --locked --offline -p inser-agents-ui --lib --quiet -- \
  review::diff_note::tests review::mission_tab::tests thread::queue_tray::tests thread::images::tests
INSER_HARNESS=mock cargo test --locked --offline -p inser-agents-shell --lib --quiet -- \
  palette::tests session_panel:: session_windows::tests view::panel_tests board::tests
make check-kernel
```

[p9]: https://docs.paradev.com/migrate-from-t3-code
[p11]: https://docs.paradev.com/recipes/race-agents
[p22]: https://docs.paradev.com/orchestration
[p23]: https://docs.paradev.com/workspaces
[p24]: https://docs.paradev.com/cloud-workspaces
[p26]: https://docs.paradev.com/multiple-windows
[p27]: https://docs.paradev.com/diff-viewer
[p28]: https://docs.paradev.com/editor
[p30]: https://docs.paradev.com/ports
[p31]: https://docs.paradev.com/browser
[p32]: https://docs.paradev.com/computer
[p33]: https://docs.paradev.com/pages
[p35]: https://docs.paradev.com/chat
[p36]: https://docs.paradev.com/supported-agents
[p40]: https://docs.paradev.com/agent-sessions
[p41]: https://docs.paradev.com/keep-agents-running
[p42]: https://docs.paradev.com/agent-status
[p43]: https://docs.paradev.com/tasks
[p44]: https://docs.paradev.com/pull-requests
[p45]: https://docs.paradev.com/remote-access
[p46]: https://docs.paradev.com/mobile
[p47]: https://docs.paradev.com/automations
[p48]: https://docs.paradev.com/usage
[p49]: https://docs.paradev.com/skills
[p50]: https://docs.paradev.com/mcp-server
[p51]: https://docs.paradev.com/plugins/overview
[p89]: https://docs.paradev.com/setup-teardown-scripts
[s8]: https://www.trysynara.com/docs/providers
[s22]: https://www.trysynara.com/docs/workflows/parallel-agents
[s23]: https://www.trysynara.com/docs/workflows/worktrees
[s24]: https://www.trysynara.com/docs/workflows/forks
[s25]: https://www.trysynara.com/docs/workflows/handoffs
[s27]: https://www.trysynara.com/docs/workflows/browser-verification
[s28]: https://www.trysynara.com/docs/workflows/headless-server
[s29]: https://www.trysynara.com/docs/workflows/pull-requests
[s30]: https://www.trysynara.com/docs/workflows/automations
[s32]: https://www.trysynara.com/docs/workflows/agent-gateway
[s33]: https://www.trysynara.com/docs/workflows/external-mcp
[s36]: https://www.trysynara.com/docs/features/mates
[s37]: https://www.trysynara.com/docs/features/hubs
[s38]: https://www.trysynara.com/docs/features/tasks-and-inbox
[s39]: https://www.trysynara.com/docs/features/remote-connections
[s41]: https://www.trysynara.com/docs/features/usage-analytics
[s43]: https://www.trysynara.com/docs/features/project-import
[s44]: https://www.trysynara.com/docs/features/composer
[s45]: https://www.trysynara.com/docs/features/connectors
[s46]: https://www.trysynara.com/docs/features/inline-visuals
[s47]: https://www.trysynara.com/docs/features/synara-design
[s48]: https://www.trysynara.com/docs/features/subagents
[s50]: https://www.trysynara.com/docs/features/thread-goals
[s51]: https://www.trysynara.com/docs/features/organize
[s52]: https://www.trysynara.com/docs/features/multiple-folders
[s53]: https://www.trysynara.com/docs/features/workspace-editor
[s56]: https://www.trysynara.com/docs/features/ios-simulator
[t4]: https://t3.codes/docs/welcome-page
[t7]: https://t3.codes/docs/thread-sidebar
[t8]: https://t3.codes/docs/composer
[t10]: https://t3.codes/docs/diffs
[t11]: https://t3.codes/docs/source-control
[t13]: https://t3.codes/docs/subagents
[t14]: https://t3.codes/docs/portable-handoffs
[t17]: https://t3.codes/docs/browser
[t20]: https://t3.codes/docs/devices
[t21]: https://t3.codes/docs/html-renders
[t22]: https://t3.codes/docs/snap-shot
[t23]: https://t3.codes/docs/voice-input
[t25]: https://t3.codes/docs/project-settings
[t26]: https://t3.codes/docs/t3-json
[t27]: https://t3.codes/docs/multi-repo-projects
[t28]: https://t3.codes/docs/workflows
[t30]: https://t3.codes/docs/tools
[t45]: https://t3.codes/docs/remote-access
[t47]: https://t3.codes/docs/mobile-notifications
[t48]: https://t3.codes/docs/guest-links
[t49]: https://t3.codes/docs/outside-agents
[t53]: https://t3.codes/docs/background-service
[t55]: https://t3.codes/docs/usage
[t57]: https://t3.codes/docs/cli
