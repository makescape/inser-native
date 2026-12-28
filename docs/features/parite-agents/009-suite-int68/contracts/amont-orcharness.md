# Contrats amont proposés · orcharness

[Spécification](../spec.md) · [Plan](../plan.md) · [Étude](../research.md) · [Méthode commune](../../plan.md#decision-harness)

Ce fichier propose les US à rédiger dans le dépôt orcharness. Il n’écrit rien là-bas. Chaque proposition part d’un cas en échec dans inser et décrit le minimum attendu de l’hôte. Les noms de champs et de protocoles sont provisoires : l’équipe orcharness choisit les noms définitifs.

Avant de rédiger une US amont, vérifier qu’un chantier existant ne la couvre pas déjà. Pour toutes, la règle d’ancien client est la même : un client qui ignore l’annonce garde le comportement actuel, et un hôte qui ne l’annonce pas ne reçoit jamais le nouveau champ.

| Réf. | Manque | US inser | Composants | Priorité inser |
|---|---|---|---|---|
| [AMONT-1](#amont-1) | Attribution de chaque résultat à une racine | [US60](../spec.md#us60) | Kernel, Bash | P1 |
| [AMONT-2](#amont-2) | Annulation et rétablissement ciblés et exclusifs | [US58](../spec.md#us58) | Kernel, Bash | P1 |
| [AMONT-3](#amont-3) | Reprise native d’une conversation externe | [US59](../spec.md#us59) | Kernel | P1 |
| [AMONT-4](#amont-4) | Jeton d’aperçu de libération | [US54](../spec.md#us54) | Kernel | P1 |
| [AMONT-5](#amont-5) | Admission idempotente relisible | [US61](../spec.md#us61) | Kernel | P2 |
| [AMONT-6](#amont-6) | Transport distant authentifié | [US62](../spec.md#us62) | Kernel, Bash | P2, si l’option B est retenue |
| [AMONT-7](#amont-7) | Ancien chemin et lecture d’un bloc à une révision | [US52](../spec.md#us52) | Kernel, Bash | P1 |
| [AMONT-8](#amont-8) | Canal client des missions | [US63](../spec.md#us63) | Kernel | P2 |
| [AMONT-9](#amont-9) | Avancer une branche publiée et passer en prête | [US56](../spec.md#us56) | Kernel | Hors clôture |
| [AMONT-10](#amont-10) | Préfixe exact, fichiers choisis et relecture d’une variante | [US73](../spec.md#us73) | Kernel | P2 |
| [AMONT-11](#amont-11) | contrôle relevé sans lien vers la révision testée | [US82](../spec.md#us82) | Kernel | P1 |
| [AMONT-12](#amont-12) | aucune application conditionnelle et idempotente d’une copie | [US84](../spec.md#us84) | Kernel | P1 |
| [AMONT-13](#amont-13) | aucun hôte ne matérialise ni ne contrôle l’assemblage | [US85](../spec.md#us85) | Kernel | P2 |
| [AMONT-14](#amont-14) | aucun inventaire des outils MCP par tâche | [US86](../spec.md#us86) | Kernel | P2 |
| [AMONT-15](#amont-15) | arrêt reçu par tâche, sans tour attendu | [US90](../spec.md#us90) | Kernel, Bash | P2 |

<a id="amont-1"></a>

## AMONT-1 · Attribuer chaque résultat à une racine

**Cas en échec** — Une session démarre avec `extraDirectories`. Dans RPC 4, `Card`, `Changes`, `AnswerCall` et `PublishCall` ne portent que la tâche, et `Changes.repo` nomme seulement la racine principale. Inser ne peut pas dire quel dépôt une approbation ou une publication vise. Il refuse donc tout départ multi-dépôt ([docs/racines-session.md](../../../../racines-session.md#écart-h-hôte)).

**Capacité attendue** — Un protocole annoncé dans `harness_status` (nom provisoire `rootAttributionProtocol`). `harness_start` rend la liste des racines réellement retenues, avec une identité stable par racine. Chaque carte, chaque fichier de diff, chaque réponse et chaque publication porte l’identité de sa racine. Une écriture sur une racine non retenue est refusée par l’hôte.

**Test de contrat proposé** — Deux dépôts avec le même chemin relatif `src/index.rs`. Une approbation sur le premier ne modifie que le premier. Une racine supprimée en cours de session rend ses cartes refusées, sans effet sur l’autre.

**État au 28 décembre 2026** — Réalisé dans les sources locales du Kernel et de Bash sous le nom proposé, `rootAttributionProtocol` 1, sans diffusion. Le dossier supplémentaire est en lecture seule pour les processus de la tâche et l’hôte y écrit un fichier par accord. Le test de contrat ci-dessus passe de bout en bout sous les deux hôtes. Sous Bash, l’agent écrit par la commande `put`. Un fichier modifié pendant un appel MCP est signalé sous son dossier, sans annulation possible. `harness_publish_changes` ne porte que sur le projet. Inser publie un dossier supplémentaire lui-même, avec `git` et `gh`. Voir [docs/racines-session.md](../../../../racines-session.md).

<a id="amont-2"></a>

## AMONT-2 · Annuler et rétablir un tour précis, seul

**Cas en échec** — `harness_undo_turn` et `harness_redo_turn` reçoivent `{ taskId }` seul (`TurnTask` du contrat 0.6.1). Si un autre tour arrive entre l’affichage et le clic, le mauvais tour peut être annulé. L’hôte peut aussi restaurer des fichiers sans le dire ([docs/annuler-un-tour.md](../../../../annuler-un-tour.md)).

**Capacité attendue** — Un protocole annoncé (nom provisoire `turnHistoryProtocol`). La demande porte le tour attendu au sommet, comme `expectedTurn` de `harness_steer`. L’hôte refuse si le sommet a changé. La réponse déclare l’effet sur les fichiers (conservés ou restaurés). L’opération est exclusive pendant son exécution et renvoie un reçu relisible.

**Test de contrat proposé** — Trois tours, annulation puis rétablissement : même ordre et même empreinte des fichiers. Un quatrième tour accepté avant le clic fait refuser l’annulation.

<a id="amont-3"></a>

## AMONT-3 · Reprendre nativement une conversation externe

**Cas en échec** — L’import d’un historique Codex ou Claude crée une archive lisible. Aucun hôte ne déclare pouvoir rouvrir la conversation d’origine dans son moteur. `harness_resume` concerne les sessions du profil, pas une conversation de CLI externe ([resume.rs](../../../../../crates/inser-agents/src/persist/imports/resume.rs)).

**Capacité attendue** — Une déclaration par fournisseur : identifiant externe réutilisable, compte auquel il appartient, accord de l’hôte. Une méthode de reprise qui accepte cet identifiant et un compte, refuse un autre compte et ne modifie jamais la source.

**Test de contrat proposé** — Une conversation Codex reprise sur le bon compte démarre un tour dans la même conversation. Sur un autre compte, refus explicite. Les fichiers sources gardent leur empreinte.

**État au 28 décembre 2026** — Réalisé dans les sources locales, sans diffusion, sous `nativeImportProtocol` 1. Claude et Codex se reprennent sous Kernel et sous Bash. Pour Codex, l’hôte ouvre un fil avec ses propres outils, vérifiés comme pour toute session, puis lui donne les éléments de la conversation avec `thread/inject_items`. La session continue dans une copie et l’original n’est jamais ouvert en écriture. Parcours et limites dans la fiche FS-09 de la recette locale et dans `docs/agents/native-import.md` d’Orcharness.

<a id="amont-4"></a>

## AMONT-4 · Libérer une copie contre un jeton d’aperçu

**Cas en échec** — `harness_worktree_release` reçoit `taskId` seul. Il n’atteste ni la version de l’aperçu confirmé ni un contrôle exclusif au moment de l’effet. Inser conserve donc toujours la copie.

**Capacité attendue** — Déjà décrite côté inser dans [docs/liberation-copie.md](../../../../liberation-copie.md). L’aperçu rend `previewToken`, `expiresAtMs` et `guarantees { exclusive, revalidated, keepsOnDrift }`. La libération prend `previewToken`. Sous verrou exclusif, l’hôte relit l’état et conserve la copie au moindre écart. Il rend un reçu relisible après une réponse perdue.

**Test de contrat proposé** — Copie propre libérée. Fichier non suivi créé après l’aperçu : copie conservée avec l’écart. Réponse perdue : le reçu relu dit ce qui a eu lieu.

<a id="amont-5"></a>

## AMONT-5 · Admettre un départ par clé idempotente

**Cas en échec** — Une règle programmée peut se déclencher deux fois pour le même créneau après une coupure. L’hôte réel n’offre ni admission par clé ni relecture d’une clé ([docs/regles-programmees.md](../../../../regles-programmees.md)).

**Capacité attendue** — Un départ accepte une clé idempotente. Une seconde demande avec la même clé rend le même résultat sans nouveau tour. Une méthode de relecture dit si une clé a été admise, et par quelle tâche.

**Test de contrat proposé** — Même clé envoyée deux fois, dont une après redémarrage de l’hôte : un seul tour. Relecture d’une clé inconnue : « non admise ».

<a id="amont-6"></a>

## AMONT-6 · Servir un transport distant authentifié

À rédiger seulement si l’option B de l’[étude](../research.md#transport-distant) est retenue.

**Cas en échec** — Ni le Kernel ni Bash n’annoncent de rattachement distant. Le seul transport de production d’inser est `Unavailable` ([docs/rattachement-agents.md](../../../../rattachement-agents.md)).

**Capacité attendue** — Un transport réseau qui authentifie l’appareil et fournit son identité, son compte et son type de client, jamais à partir d’un champ saisi. Il distingue « rien n’a été remis » de « effet incertain ». La révocation coupe les flux ouverts. La piste rejoint l’US « Transport » de la [compatibilité orcharness](../../../compatibilite-orcharness/spec.md#us-6-transport).

**Test de contrat proposé** — Deux hôtes homonymes. Un message n’atteint que la session choisie. Un appareil révoqué est refusé à la reconnexion.

**État au 28 décembre 2026** — Réalisé côté Inser, sans changement du harness ni diffusion. Un appareil s’associe par un code, sur le même ordinateur ou depuis un autre par un accès SSH existant. OpenSSH relie deux sockets privés et Inser garde l’identité, les droits et la révocation. Aucun port n’est ouvert. Reste un essai entre deux postes réels. Voir la fiche MD-03 de la recette locale et [docs/association-appareils.md](../../../../association-appareils.md).

<a id="amont-7"></a>

## AMONT-7 · Ancien chemin et lecture d’un bloc à une révision

**Cas en échec** — `FileChange` n’a pas d’ancien chemin. Une note posée côté avant sur un fichier renommé perd sa référence. Charger un bloc omis du diff demande une lecture de lignes à une révision que le contrat n’offre pas. Inser lit alors Git localement, ce qui est désactivé pour une copie distante ou sous harness simulé.

**Capacité attendue** — `FileChange.oldPath` optionnel pour un renommage ou une copie. Une lecture bornée de lignes d’un fichier à une révision donnée (nom provisoire `changes.block`), en lecture seule.

**Test de contrat proposé** — Renommage `a.rs` vers `b.rs` : `oldPath` vaut `a.rs`. Lecture des lignes 40 à 60 de `a.rs` à la révision de base : contenu exact, refus au-delà de la borne.

<a id="amont-8"></a>

## AMONT-8 · Recevoir les capacités de mission du client

**Cas en échec** — Inser sait approuver une révision et lire un instantané (`missionRevisionApproval`, `missionSnapshot`), mais aucune connexion ne permet de l’annoncer. Les critères AC-5.4 et AC-5.7 de DEV-INS-8 dépendent du contrat parent. L’assemblage et le budget partagé visés par DEV-INS-7 ont été retirés du RPC.

**Capacité attendue** — Réutiliser [DEV-TOAUTH-33](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-TOAUTH-33) et ses suites (DEV-TOAUTH-40 à 42) plutôt qu’une nouvelle US. Y ajouter si besoin l’annonce des capacités du client à la connexion et sa confirmation par l’hôte. Décider si l’assemblage et le budget partagé reviennent ou sont abandonnés : inser retire alors définitivement les écrans de DEV-INS-7.

**Test de contrat proposé** — Un client annonce ses capacités. L’hôte les confirme et refuse une seconde décision sur la même révision.

<a id="amont-9"></a>

## AMONT-9 · Avancer une branche publiée et passer en prête

**Cas en échec** — Après une première publication, inser ne peut ni pousser un correctif sur la même branche sans réécriture garantie, ni passer la PR de brouillon à prête. Ces deux actions restent indisponibles, avec leur raison ([publication.rs](../../../../../crates/inser-agents/src/review/publication.rs)).

**Capacité attendue** — Une publication complémentaire qui refuse si la tête distante n’est pas celle attendue (avance rapide seulement). Un passage en prête, séparé, avec son propre reçu. Chacun derrière une capacité annoncée distincte.

**Test de contrat proposé** — Tête distante attendue : avance acceptée. Tête distante différente : refus sans push. Passage en prête : un seul changement d’état relu sur la forge.

<a id="amont-10"></a>

## AMONT-10 · Créer une variante qualifiée depuis un point du fil

**Cas en échec** — Cas en échec : `harness_fork_task` reçoit `taskId`, `checkpoint` et `forkId`. L’hôte ne garantit ni que le moteur de la copie reprend exactement les échanges antérieurs au point, ni la copie des fichiers courants et des non suivis choisis, ni une relecture après réponse perdue. Inser se limite donc à récupérer le texte ([docs/variante-fil.md](../../../../../docs/variante-fil.md)).

**Capacité attendue** — Un protocole annoncé dans `harness_status` (nom provisoire `variantForkProtocol`). La demande porte `variantId` idempotent, le point (`anchorTurn` ou `base`), `files` valant `keep` ou `fromPoint` et la liste `untracked` choisie. L’hôte crée une copie isolée, reprend le préfixe exact dans le moteur, ne modifie jamais la source et rend un reçu (`prefixDigest`, `treeDigest`, chemins copiés) relisible par `variantId`.

**Test de contrat proposé** — Quatre messages, variante depuis le deuxième : le moteur de la copie ne voit que le premier échange et l’arbre correspond au choix. Même `variantId` envoyé deux fois, dont une après redémarrage de l’hôte : une seule tâche. La source garde la même empreinte.

<a id="amont-11"></a>

## AMONT-11 · Lier un contrôle à la révision testée

**Cas en échec** — Cas en échec : `goal.checked` rend `{ id, ok, tree, results }`. `tree` est un arbre Git, alors que `harness_changes.checkpoint` et `checkpoint.created` portent un commit. Aucun lien n’est démontré, et inser ne joint ni par l’heure ni par la séquence ([docs/preuves-comparaison.md](../../../../../docs/preuves-comparaison.md)). Un objectif atteint reste « À vérifier » et une comparaison réelle n’a aucun test comparable.

**Capacité attendue** — Un protocole annoncé dans `harness_status` (nom provisoire `checkRevisionProtocol`). Chaque `goal.checked` porte le checkpoint testé (`checkpoint`, un commit) en plus de `tree`. Un contrôle lancé sur un état sans checkpoint le dit (`checkpoint: null`). Les champs actuels restent.

**Test de contrat proposé** — Deux tours, un checkpoint chacun, un contrôle après chaque : chaque `goal.checked` nomme son checkpoint, égal à `harness_changes.checkpoint` relu juste après. Un fichier modifié hors tour avant le contrôle donne `checkpoint: null`.

<a id="amont-12"></a>

## AMONT-12 · Appliquer un diff relu, sous condition et une seule fois

**Cas en échec** — Cas en échec : `harness_apply_changes` ne prend que `{taskId}` et refuse une session `inPlace` (« this session already works in its folder »). Il ne connaît ni le projet relu, ni la version du diff, ni une clé d’idempotence, et n’offre aucune lecture de reçu. Inser bloque donc l’application d’un essai comparé ([docs/application-comparaison.md](../../../../../docs/application-comparaison.md)).

**Capacité attendue** — Une capacité annoncée séparément (nom provisoire `conditionalApplyProtocol`). Pour une tâche `inPlace` dont le dossier diffère du projet cible, la demande porte `{taskId, applyId, expectedCheckpoint, target: {repo, head, dirtyDigest}}`. L’hôte écrit ce diff dans ce projet ou refuse (`checkpoint_changed`, `target_changed`, `conflict`). Un même `applyId` rend le même reçu sans réécrire. `harness_apply_receipt {applyId}` rend `{applyId, files, targetAfter: {revision, dirty, digest}}` ou « jamais appliquée ».

**Test de contrat proposé** — Copie propre appliquée : reçu et `git diff` du projet identiques au diff. Projet modifié après la revue : `target_changed`, projet intact. Même `applyId` envoyé deux fois, dont une après redémarrage de l’hôte : une seule écriture, même reçu.

<a id="amont-13"></a>

## AMONT-13 · Matérialiser et vérifier un assemblage de mission

**Cas en échec** — Cas en échec : l’assemblage de DEV-INS-7 (`harness_plan_assembly`, `harness_budget_pool`) a été retiré du RPC. Aucun hôte n’annonce `assemblyProtocol` : inser n’offre que le mode manuel sur Kernel et Bash, et le contrat `AssemblyHost` ne tourne que sur un double en mémoire ([docs/assemblage-mission.md](../../../../../docs/assemblage-mission.md)).

**Capacité attendue** — À rédiger seulement si la décision d’AMONT-8 rétablit l’assemblage, et dans les suites de DEV-TOAUTH-33 si elles portent les missions. Un protocole annoncé (nom provisoire `assemblyProtocol`) : `snapshot`, `propose` versionné et idempotent, `reserve` tout ou rien, `materialize` idempotent par proposition avec empreinte attendue, `read` par identifiant (`NotCreated`, `Pending`, `Found`), `check` lié à l’empreinte de la copie, `start_dependent` refusé si une contribution a changé.

**Test de contrat proposé** — Deux producteurs et un dépendant : une copie, un contrôle réel, un départ. `materialize` renvoyé après une réponse perdue : même copie, aucune seconde. Une contribution en borne après le contrôle : `start_dependent` refusé.

<a id="amont-14"></a>

## AMONT-14 · Lister les outils MCP d’une tâche

**Cas en échec** — Cas en échec : `harness_mcp_statuses {taskId}` rend l’état de chaque serveur, sans ses outils. Ni 0.6.1 ni 0.6.8 n’offre de méthode qui liste les outils d’une tâche. Inser affiche donc « Ce harness ne fournit pas la liste des outils disponibles dans cette session ».

**Capacité attendue** — Une méthode annoncée (nom provisoire `harness_mcp_tools {taskId, name}`) qui rend les outils que le moteur de la tâche voit réellement pour ce serveur, `[{name, description, readOnly?}]`, avec l’heure de lecture et l’identité de la connexion. Un serveur non connecté rend une erreur distincte, jamais une liste vide.

**Test de contrat proposé** — Serveur à trois outils connecté dans A seulement : A en rend trois, B rend « non connecté ». Serveur arrêté : erreur distincte, pas de liste vide.

<a id="amont-15"></a>

## AMONT-15 · Arrêter un tour précis, de façon atomique

**Cas en échec** — Cas en échec : `harness_stop` et `harness_interrupt` reçoivent `{ taskId }` seul. Inser vérifie le tour juste avant l’appel, mais si un nouveau tour commence entre ce contrôle et l’effet, l’hôte l’arrête. Une réponse perdue laisse l’arrêt incertain sans moyen de le relire.

**Capacité attendue** — Un protocole annoncé dans `harness_status` (nom provisoire `turnStopProtocol`). `harness_stop` accepte `expectedTurn`, comme `harness_steer`. L’hôte refuse sous son propre verrou si le tour actif diffère, rend le numéro du tour arrêté et un reçu relisible par identifiant de requête après une réponse perdue.

**Test de contrat proposé** — Deux tours successifs. Arrêt avec `expectedTurn` du premier après le départ du second : refus, le second continue. Arrêt avec le bon tour : arrêté, la réponse le nomme. Réponse perdue : la relecture du reçu donne le même résultat, sans second arrêt.
