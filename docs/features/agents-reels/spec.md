# Spec - Mode Agents réel (worktrees, agents Claude / Codex)

> **Nom du harness.** Document écrit quand le harness s'appelait termorcharness (RPC 1 et 2) : ces mentions sont historiques. Le harness actuel est orcharness (`makescape/orcharness`, daemon `orcharness-kerneld`, RPC 4). Voir le [README](../../../README.md#orcharness-en-développement).

- **Slug :** agents-reels
- **Date :** 2026-11-29
- **Statut :** En pause (2026-11-29), était Approuvée (2026-11-29)

> **Statut : en pause (2026-11-29)**
>
> Stratégie changée par l'utilisateur : inser ne pilotera pas directement Claude Code, Codex et les agents ACP. Il devient la **façade desktop de termorcharness**, le harness Rust qui tient déjà le contrat RPC `harness_*`, le noyau `run_code`, les checkpoints et les worktrees.
> termorcharness ne tourne pas encore sous Windows ; en attendant, le mode Agents est branché sur un **mock qui parle exactement le contrat termorcharness**.
> Suite : [agents-harness-mock](../agents-harness-mock/spec.md). Ce document reste la référence pour les essais Windows, la matrice de capacités et la réponse à la revue Codex.

## Contexte

Le mode Agents d'inser existe visuellement (`crates/inser-agents*/` : sidebar en arbre, Board, volets, panneau de contexte) mais tourne sur des **données fictives** (`crates/inser-agents/src/store/`). Il faut le rendre réel : piloter les agents de code que l'utilisateur a déjà (Claude Code 2.1, Codex 0.172, installés et connectés à leur abonnement) depuis inser, plusieurs en parallèle, chacun isolé dans son worktree git, avec revue du diff et livraison en PR.

Le modèle retenu est celui d'**Orca** (orca.dev), complété par ce qu'ont en commun Synara, Paseo et Paradev :

- l'unité de travail est le **worktree** : une tâche = un vrai `git worktree` + sa branche, créé par inser à partir d'une ref de base ;
- dans un worktree on ouvre des **onglets** : une session d'agent en **Chat** (transcript structuré + compositeur) ou en **Terminal** (le CLI de l'agent dans un vrai terminal), et le **diff** du worktree ;
- les agents tournent sur **l'abonnement de l'utilisateur** : inser lance ses CLI, il n'appelle aucune API de modèle ;
- les autorisations se règlent par session (Demander, Éditions auto, Auto, Accès complet) et les demandes d'approbation arrivent dans le fil.

Les choix déjà tranchés : contrat d'agent propre à inser calqué sur celui de `termorcharness` (qui viendra plus tard comme troisième moteur derrière le même contrat) ; v1 = Claude Code et Codex pilotés directement ; machine locale uniquement.

## User stories

- **US-1** - En tant que développeur, je veux **ajouter mes dépôts** au mode Agents et voir leurs worktrees, pour organiser mon travail d'agents par projet.
- **US-2** - En tant que développeur, je veux **créer un worktree** pour une tâche (nom, branche, ref de départ, agent), pour faire travailler un agent sans toucher à mon checkout principal ni aux autres agents.
- **US-3** - En tant que développeur, je veux **lancer une session d'agent** (Claude Code ou Codex) dans un worktree, en **Chat** ou en **Terminal**, pour lui confier la tâche avec l'interface que je préfère.
- **US-4** - En tant que développeur, je veux **suivre en direct** ce que fait l'agent (texte, réflexion, appels d'outils, fichiers touchés) et **lui répondre ou l'interrompre**, pour garder la main.
- **US-5** - En tant que développeur, je veux **choisir le niveau d'autorisation** de chaque session et **approuver ou refuser** ses demandes depuis inser, pour décider de ce que l'agent peut faire sans le surveiller en permanence.
- **US-6** - En tant que développeur, je veux voir **d'un coup d'œil l'état de toutes les sessions** (sidebar et Board : en cours, attend ta réponse, en revue, prêt à merger), pour savoir où intervenir.
- **US-7** - En tant que développeur, je veux **relire le diff** d'un worktree, **committer, pousser et ouvrir une PR**, puis **supprimer le worktree**, pour livrer le travail retenu et jeter le reste.
- **US-8** - En tant que développeur, je veux **retrouver mes worktrees et mes conversations** après un redémarrage d'inser et **reprendre** une session, pour ne rien perdre.
- **US-9** - En tant que développeur, je veux **afficher plusieurs sessions côte à côte** (split), pour surveiller plusieurs agents à la fois.

## Parcours utilisateur

### Créer un worktree et lancer un agent (US-1 à US-3)

```mermaid
flowchart TD
    start(["Mode Agents"]) --> repo{"Le dépôt est-il ajouté ?"}
    repo -- "non (AC-1.1)" --> add["Ajouter un dépôt :<br/>dialogue de dossier"]
    add -- "pas un dépôt git (AC-1.3)" --> errRepo["Message : pas un dépôt git<br/>(proposer git init)"]
    add -- "ok" --> listed["Dépôt dans la sidebar<br/>avec son checkout principal"]
    repo -- "oui" --> listed
    listed --> create["+ sur le dépôt : Créer un worktree (AC-2.1)"]
    create --> form["Nom, branche, ref de départ, agent, Chat ou Terminal"]
    form -- "branche déjà prise (AC-2.3)" --> errBranch["Erreur sur le champ, rien n'est créé"]
    form -- "git échoue (AC-2.4)" --> errGit["Erreur git affichée,<br/>dossier partiel nettoyé"]
    form -- "ok" --> wt["Worktree créé sous ~/.inser/worktrees"]
    wt --> agent{"Agent choisi ?"}
    agent -- "aucun (AC-2.2)" --> term["Onglet terminal vide dans le worktree"]
    agent -- "Chat (AC-3.1)" --> chat["Onglet Chat : session structurée"]
    agent -- "Terminal (AC-3.2)" --> cli["Onglet Terminal : CLI de l'agent"]
    chat -- "CLI introuvable (AC-3.4)" --> errCli["Carte : agent non installé / non connecté"]
    cli -- "CLI introuvable (AC-3.4)" --> errCli
```

### Vie d'une session Chat (US-4 à US-6)

```mermaid
stateDiagram-v2
    [*] --> Demarrage
    Demarrage --> EnCours: premier message envoyé (AC-4.1)
    EnCours --> AttendReponse: demande d'approbation (AC-5.2)
    AttendReponse --> EnCours: approuvé / refusé (AC-5.3)
    EnCours --> AttendReponse: tour terminé, attend ton message (AC-4.3)
    AttendReponse --> EnCours: nouveau message (AC-4.2)
    EnCours --> AttendReponse: interrompu (AC-4.4)
    EnCours --> Erreur: le CLI s'arrête (AC-4.5)
    Erreur --> EnCours: reprendre (AC-8.2)
    AttendReponse --> [*]: session fermée
```

### Revue et livraison (US-6, US-7)

```mermaid
flowchart LR
    idle["Worktree avec changements"] -- "onglet Diff (AC-7.1)" --> diff["Fichiers modifiés + diff"]
    diff -- "Committer (AC-7.2)" --> commit["Commit sur la branche du worktree"]
    commit -- "Créer la PR (AC-7.3)" --> pr["gh pr create"]
    pr -- "gh absent / non connecté (AC-7.4)" --> errGh["Message + commande à lancer"]
    pr --> review["Board : En revue (AC-6.3)"]
    review -- "checks OK + mergeable (AC-6.4)" --> ready["Board : Prêt à merger"]
    ready -- "Merger (AC-7.5)" --> merged["gh pr merge"]
    merged -- "Supprimer le worktree (AC-7.6)" --> gone["Worktree et branche supprimés"]
```

## Critères d'acceptation

### US-1 - Dépôts

- **AC-1.1** - Ajouter un dépôt
  - Given le mode Agents ouvert
  - When je choisis « Ajouter un dépôt » et sélectionne un dossier qui est la racine d'un dépôt git
  - Then le dépôt apparaît sous « Projets » avec son **checkout principal** (étiqueté « principal », sa branche courante) et ses worktrees existants détectés par `git worktree list`
- **AC-1.2** - Persistance
  - Given des dépôts ajoutés
  - When je relance inser
  - Then les mêmes dépôts sont listés dans le même ordre
- **AC-1.3** - Dossier qui n'est pas un dépôt
  - Given un dossier sans `.git`
  - When je l'ajoute
  - Then un message l'indique et rien n'est ajouté
- **AC-1.4** - Retirer un dépôt
  - Given un dépôt sans session en cours
  - When je le retire
  - Then il disparaît de la sidebar ; ni ses fichiers ni ses worktrees ne sont supprimés du disque

### US-2 - Worktrees

- **AC-2.1** - Créer un worktree
  - Given un dépôt ajouté
  - When je clique sur « + », saisis un nom (ou le laisse vide), garde la ref de départ par défaut (branche par défaut du dépôt) et valide
  - Then inser crée la branche (`<nom>` en kebab-case ; nom généré si vide) et un `git worktree` dans `~/.inser/worktrees/<dépôt>/<nom>`, l'ajoute sous le dépôt et l'ouvre
- **AC-2.2** - Sans agent
  - Given le formulaire de création
  - When je ne choisis pas d'agent
  - Then le worktree s'ouvre sur un onglet terminal dont le dossier courant est le worktree
- **AC-2.3** - Branche déjà existante
  - Given une branche `fix-login` déjà extraite dans un autre worktree
  - When je crée un worktree `fix-login`
  - Then le formulaire signale le conflit et propose `fix-login-2` ; rien n'est créé tant que je n'ai pas validé
- **AC-2.4** - Échec git
  - Given une création qui échoue côté git
  - When l'erreur survient
  - Then le message de git est affiché et aucun dossier ni branche partiels ne restent
- **AC-2.5** - Travailler dans le checkout principal
  - Given un dépôt
  - When je lance une session sur son checkout principal
  - Then la session travaille dans le dossier du dépôt ; si une autre session y tourne déjà, inser le signale et propose de créer un worktree à la place

### US-3 - Lancer une session

- **AC-3.1** - Session Chat
  - Given un worktree
  - When j'ouvre une session Chat avec Claude Code ou Codex
  - Then un onglet Chat s'ouvre (transcript vide + compositeur avec agent, modèle, mode d'autorisation) et le CLI est lancé dans le dossier du worktree à l'envoi du premier message
- **AC-3.2** - Session Terminal
  - Given un worktree
  - When j'ouvre une session Terminal avec un agent
  - Then un onglet terminal s'ouvre dans le worktree et y lance la commande de l'agent (`claude`, `codex`, ou la commande configurée)
- **AC-3.3** - Plusieurs sessions par worktree
  - Given un worktree avec une session ouverte
  - When j'en ouvre une autre
  - Then les deux coexistent en onglets du même worktree
- **AC-3.4** - Agent indisponible
  - Given un CLI absent du PATH ou non connecté
  - When je lance la session
  - Then une carte l'explique (non installé / connexion requise) avec la commande à lancer, et la session ne passe pas « En cours »
- **AC-3.5** - Réglages des agents
  - Given les réglages
  - When j'ouvre la section Agents
  - Then je vois pour Claude Code et Codex : chemin détecté et version, commande et arguments, Chat ou Terminal par défaut, mode d'autorisation par défaut

### US-4 - Suivre et piloter

- **AC-4.1** - Flux en direct
  - Given une session Chat en cours
  - When l'agent écrit, réfléchit ou appelle un outil
  - Then le texte s'affiche au fil de l'eau, la réflexion en italique repliable, chaque appel d'outil en ligne compacte (outil, cible, + / − lignes pour une édition) dépliable sur son entrée et sa sortie
- **AC-4.2** - Répondre
  - Given une session qui attend mon message
  - When j'envoie un message
  - Then il s'ajoute au transcript et l'agent reprend le même fil (même conversation côté CLI)
- **AC-4.3** - Fin de tour
  - Given un tour terminé
  - When l'agent rend la main
  - Then le tour affiche sa durée et son modèle, et la session passe « Attend ta réponse »
- **AC-4.4** - Interrompre
  - Given une session en cours
  - When je clique Stop ou presse Échap dans le compositeur
  - Then le tour s'arrête, le transcript le note, la session reste utilisable
- **AC-4.5** - Arrêt inattendu
  - Given une session en cours
  - When le CLI s'arrête en erreur
  - Then la session passe « Erreur » avec le message, et propose de reprendre

### US-5 - Autorisations

- **AC-5.1** - Modes
  - Given une session Chat
  - When j'ouvre le sélecteur du compositeur
  - Then je choisis parmi **Plan** (lecture seule), **Demander**, **Éditions auto**, **Accès complet** ; le choix s'applique au tour suivant et le mode par défaut vient des réglages (Demander à l'installation)
- **AC-5.2** - Demande d'approbation
  - Given une session en mode Demander
  - When l'agent veut lancer une commande ou modifier un fichier
  - Then une carte apparaît dans le fil (« Lancer cette commande ? » / « Modifier ce fichier ? », avec la commande ou le diff), et la session passe « Attend ta réponse »
- **AC-5.3** - Répondre à la demande
  - Given une carte d'approbation
  - When je choisis **Autoriser une fois** (bouton principal), **Toujours pour cette session**, **Refuser** ou **Annuler le tour**
  - Then la réponse est transmise à l'agent, la carte affiche le choix fait (« Autorisé », « Refusé »…), et « Toujours » n'est plus redemandé pour la même action dans cette session
- **AC-5.4** - Questions et plans
  - Given une session en Accès complet
  - When l'agent pose une question ou présente un plan
  - Then la carte s'affiche quand même et attend ma réponse
  - > **Proposition de révision (design du 2026-11-29, à valider)** - Essais réels (design, annexe A.11 et A.13) : Claude Code pose ses questions (`AskUserQuestion`) et présente ses plans (`ExitPlanMode`) par une demande bloquante, y compris en Accès complet. Codex 0.172 n'a de question bloquante (`request_user_input`) qu'en mode **Plan**, et n'a jamais de demande « valider ce plan » : en Plan, le tour se termine sur le plan. Texte proposé :
    - Given une session dans n'importe quel mode
    - When l'agent pose une question bloquante ou présente un plan à valider
    - Then une carte s'affiche et attend ma réponse ; pour Codex hors mode Plan, une question arrive comme message et la session passe « Attend ta réponse » ; pour Codex en mode Plan, le plan termine le tour et la carte « Plan » propose « Implémenter » (nouveau tour dans le mode choisi) ou « Continuer à planifier »
- **AC-5.5** - Notification
  - Given inser en arrière-plan
  - When une session passe « Attend ta réponse »
  - Then une notification système est envoyée, et la cloche de la barre de titre compte les sessions qui m'attendent

### US-6 - États et Board

- **AC-6.1** - État dans la sidebar
  - Given des sessions actives
  - When je regarde la sidebar
  - Then chaque worktree montre l'état de sa session la plus prioritaire : Attend ta réponse > Erreur > En cours > En revue > Prêt à merger > Inactif
- **AC-6.2** - Board
  - Given des worktrees avec sessions
  - When j'ouvre le Board
  - Then chaque worktree est une carte dans la colonne de son état (En cours, Attend ta réponse, En revue, Prêt à merger), avec titre, branche, agent, activité en cours et ancienneté
- **AC-6.3** - En revue
  - Given un worktree dont la branche a une PR ouverte
  - When le Board se met à jour
  - Then la carte est « En revue » avec le numéro de PR, l'état des checks et le nombre de commentaires
- **AC-6.4** - Prêt à merger
  - Given une PR dont les checks passent et qui est mergeable
  - When le Board se met à jour (à l'ouverture et toutes les 60 s au plus)
  - Then la carte passe « Prêt à merger » avec un bouton Merger

### US-7 - Revue et livraison

- **AC-7.1** - Diff
  - Given un worktree modifié
  - When j'ouvre son onglet Diff
  - Then je vois l'arbre des fichiers modifiés (statut, + / −) et le diff du fichier sélectionné par rapport à la ref de départ ; « Ouvrir dans Editor » ouvre le fichier dans le mode Editor
- **AC-7.2** - Commit et push
  - Given des changements
  - When je saisis un message et committe, puis pousse
  - Then le commit est fait sur la branche du worktree et poussé vers `origin` (création de l'amont au premier push)
- **AC-7.3** - PR
  - Given une branche poussée
  - When je clique « Créer la PR »
  - Then inser lance `gh pr create` (titre et corps préremplis depuis la tâche, modifiables) et affiche le lien de la PR
- **AC-7.4** - gh indisponible
  - Given `gh` absent ou non connecté
  - When je crée la PR
  - Then un message l'indique avec la commande à lancer ; commit et push restent possibles
- **AC-7.5** - Merger
  - Given une carte « Prêt à merger »
  - When je clique Merger et confirme
  - Then inser lance `gh pr merge` et la carte quitte le Board
- **AC-7.6** - Supprimer un worktree
  - Given un worktree
  - When je le supprime
  - Then inser confirme (en signalant les changements non committés ou non poussés), arrête ses sessions, retire le worktree et, si je le coche, sa branche locale ; seul un worktree créé par inser peut être supprimé ainsi

### US-8 - Persistance et reprise

- **AC-8.1** - Retrouver
  - Given des worktrees et des sessions Chat
  - When je relance inser
  - Then les worktrees, leurs onglets et le transcript de chaque session Chat sont restaurés ; aucune session n'est relancée d'office
- **AC-8.2** - Reprendre
  - Given une session restaurée ou en erreur
  - When j'envoie un message
  - Then inser relance le CLI en reprenant la même conversation (identifiant de session de l'agent) et le fil continue
- **AC-8.3** - Worktree disparu
  - Given un worktree supprimé hors d'inser
  - When inser démarre
  - Then le worktree est marqué « introuvable » avec Retirer

### US-9 - Split

- **AC-9.1** - Côte à côte
  - Given deux onglets ouverts (mêmes ou différents worktrees)
  - When je glisse un onglet sur le bord d'un volet, ou choisis une disposition
  - Then la zone se divise et chaque volet garde son onglet ; le panneau de contexte suit le volet actif
- **AC-9.2** - Fermer un volet
  - Given deux volets
  - When j'en ferme un
  - Then l'autre reprend toute la place

## Hors périmètre (v1)

- Machines SSH, serveur distant, VM ; Orca Bots, automatisations, connecteurs Slack / Linear, app mobile.
- Orchestration coordinateur / workers (un agent qui lance d'autres agents).
- Agents autres que Claude Code et Codex **en Chat** (tout CLI reste lançable en Terminal via une commande personnalisée).
- `termorcharness` comme moteur (prévu derrière le même contrat, plus tard).
- Navigateur intégré dans un worktree, annotations inline sur le diff, scripts setup/teardown, `.worktreeinclude`.
- Création d'un worktree depuis une issue GitHub / Linear ou une PR existante.

## Hypothèses

- Claude Code est piloté par son mode JSON en flux (`claude -p --input-format stream-json --output-format stream-json`), les approbations par ses demandes de contrôle (`can_use_tool`) ; Codex par `codex app-server` (JSON-RPC, demandes `requestApproval`). À confirmer dans le design par un essai réel sur Windows.
- L'utilisateur est déjà connecté à ses abonnements dans les CLI ; inser ne gère pas la connexion.
- Les worktrees sont rangés sous `~/.inser/worktrees/<dépôt>/<nom>` ; les données (dépôts, worktrees, sessions, transcripts) vont dans le store SQLite existant (`crates/inser-core/src/store/`).
- Les données fictives de `crates/inser-agents/src/store/` disparaissent : sans dépôt ajouté, le mode Agents affiche un état vide « Ajoute un dépôt ».

## Questions ouvertes

- [ ] Split : réutiliser le moteur de groupes de l'éditeur (glisser un onglet sur un bord, n volets) ou garder 1–2 volets avec les boutons de disposition actuels ?
- [ ] Nom généré quand le champ est vide : à la Orca (nom d'animal marin) ou dérivé du premier message ?
- [ ] Le mode Terminal doit-il aussi alimenter l'état de la session (ex. détecter « attend ta réponse ») ou rester un simple terminal en v1 ?
