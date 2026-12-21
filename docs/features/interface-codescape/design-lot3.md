# Conception - Lot 3 : conversation et champ de message

> **Nom du harness.** Document écrit quand le harness s'appelait termorcharness (RPC 1 et 2) : ces mentions sont historiques. Le harness actuel est orcharness (`makescape/orcharness`, daemon `orcharness-kerneld`, RPC 4). Voir le [README](../../../README.md#orcharness-en-développement).

> **inser natif.** Document écrit pour l'app d'origine (Tauri 2 + React 19), gardé pour l'historique des choix ; le comportement décrit reste la référence. Les chemins `src/…` sont remplacés par leur module Rust ; les autres noms `.ts` / `.tsx` se retrouvent dans la table de correspondance de [docs/README.md](../../README.md). Équivalences : CodeMirror → éditeur de gpui-kit (tree-sitter) ; xterm.js → `alacritty_terminal` (`inser-terminal`) ; `localStorage` / IndexedDB → fichiers JSON du dossier de données ; commandes Tauri (`invoke`, `Channel`) → appels directs à `inser-core` ; `inser.harness` / `inser.mock.*` → `INSER_HARNESS=mock`.

- **Spec :** [spec.md](spec.md), AC-3.1 à AC-3.6
- **Date :** 2026-11-30
- **Statut :** Approuvée le 2026-11-30

## Ce qu'impose le harness

termorcharness **refuse un envoi pendant un tour** (« la tâche travaille déjà ») tant que ses drapeaux d'orchestration sont coupés. La file d'attente vit donc dans inser. Il offre en revanche une clé d'idempotence par tâche, gardée aussi longtemps que son journal.

## Ce que tu verras

| Élément | AC | Comportement |
|---|---|---|
| Pièces jointes | 3.1 | menu « + », collage, glisser-déposer ; puces avec taille ; 20 fichiers et 64 Mio au plus, erreurs nommées ; dans le fil, des puces au lieu de la liste de chemins |
| File d'attente | 3.2 | pendant un tour, Entrée met en file ; un plateau au-dessus du champ : monter, modifier, envoyer maintenant, supprimer ; un envoi par tour |
| Reprise | 3.3 | Stop ou échec : file suspendue avec « Reprendre » ; réponse perdue ou redémarrage : message « incertain », jamais renvoyé seul |
| Brouillons | 3.4 | texte et fichiers gardés par session et pour la nouvelle session, y compris après redémarrage |
| `@` et `/` | 3.4 | `@` cite une session du même projet ; `/` : nouvelle session, MCP, plan, défaut, modèle, rapide |
| Dans le fil | 3.5 | Ctrl+F avec compteur et dépliage ; Alt+Page préc./suiv. d'un tour à l'autre ; carte des fichiers modifiés sous le dernier tour ; long fil fluide |
| Nouvelle session | 3.6 | « Que doit faire l'agent ? », ligne qui annonce ce que fera l'envoi |
| Près du champ | 3.6 | carte de confiance du projet (« Pas maintenant » d'abord) ; usage du contexte |

## Architecture

```mermaid
flowchart LR
    composer["Composer + QuickStart [modifiés]"] --> drafts["drafts.ts [nouveau]"]
    composer --> queue["queue.ts [nouveau]"]
    composer --> mentions["mentions.ts [nouveau]"]
    drafts --> idb["IndexedDB [nouveau]"]
    queue --> idb
    queue -- "send / resume + clé" --> harness["termorcharness"]
    harness -- "journal : preuve d'envoi" --> queue
    harness -- "journal : contexte" --> context["contextUsage.ts [nouveau]"]
    timeline["Timeline virtualisée [modifiée]"] --> find["FindBar [nouveau]"]
    timeline --> summary["ChangesCard [nouveau]"]
    classDef new fill:#d4f8d4,stroke:#2e7d32,color:#000
    class drafts,queue,mentions,idb,context,find,summary new
```

## Un message en file

```mermaid
stateDiagram-v2
    [*] --> Attente: Entrée pendant un tour
    Attente --> EnVol: tâche libre, file non suspendue
    EnVol --> Livre: réponse du harness
    EnVol --> Attente: refus (file suspendue)
    EnVol --> Incertain: réponse perdue ou app fermée
    Incertain --> Livre: preuve au journal
    Incertain --> Absent: tâche libre, aucune trace
    Absent --> EnVol: « Renvoyer », même clé
    Livre --> [*]
```

## Envoi sans doublon

```mermaid
sequenceDiagram
    participant C as Composer
    participant Q as queue.ts
    participant D as IndexedDB
    participant H as termorcharness
    C->>Q: message
    Q->>D: écrit (en attente)
    Note over Q: la tâche devient libre
    Q->>D: marque « en vol »
    Q->>H: harness_send, idempotencyKey = id du message
    alt réponse
        H-->>Q: ok
        Q->>D: retire
    else coupure
        Q->>D: marque « incertain »
        Q->>H: harness_journal
        H-->>Q: trace de la clé, ou rien
    end
```

## Solution

- **Stockage** : IndexedDB, intégré à la webview, sans code Rust. `localStorage` (environ 5 Mo) ne tient pas des pièces jointes.
- **Clé d'idempotence** : l'identifiant du message. Même renvoyé, le harness ne le met pas deux fois. Une session fermée ou en échec passe par `harness_resume` avec la même clé.
- **Glisser-déposer** : `dragDropEnabled: false` dans `tauri.conf.json`, pour que la webview reçoive les fichiers. Aucun autre code d'inser n'utilise le dépôt natif.
- **`@` et `/`** : `@` n'envoie que le texte `@titre` ; les commandes `/` agissent dans la fenêtre. Seul `/goal` serait compris du harness, il reste hors périmètre.
- **Usage du contexte** : le harness ne le donne pas. Il est reconstruit à partir de son journal, comme Codescape : absent avant la fin du premier tour, et « — » si le relevé est tronqué.
- **Nouvelle session** : `folderKind` rend aussi la raison (`no-repository`, `no-commit`, `in-place`, `missing`), à ajouter au contrat. L'ancien dialogue `NewTaskDialog`, que plus rien n'ouvre, est supprimé.

## Alternatives écartées

- **Allumer les drapeaux d'orchestration** pour utiliser la file du harness : ils changent le comportement de toute la machine et restent expérimentaux.
- **Preuve d'envoi par le texte** (Codescape) : la clé d'idempotence est plus sûre.
- **Ctrl+Alt+Page** pour sauter de tour : sur un clavier français, Ctrl+Alt vaut AltGr.

## Risques

| Risque | Parade |
|---|---|
| Message envoyé deux fois | clé d'idempotence, écriture avant l'appel, aucun renvoi automatique d'un message incertain |
| 64 Mio de pièces jointes : environ 88 Mo à travers l'application | limites vérifiées avant lecture, envoi signalé en cours |
| La virtualisation casse le collage en bas ou la recherche | virtualiser par tour au-delà de 16 tours seulement, tests sur un long fil |
| Modifier `tauri.conf.json` relance l'application | fait en une fois, prévenu avant |

## Découpage en deux temps

1. **Écrire** : brouillons, file d'attente, pièces jointes, `@` et `/` (AC-3.1 à 3.4).
2. **Lire et démarrer** : recherche, saut de tour, carte des changements, long fil, nouvelle session, confiance, contexte (AC-3.5 et 3.6).

Je vérifie à l'écran entre les deux.

## Réalisé : Écrire (C1 à C4)

- **Fichiers** : `compose/storage.ts` (IndexedDB, écritures `durability: "strict"`, version en mémoire), `compose/drafts.ts`, `compose/queue.ts` (pur), `compose/attachments.ts`, `compose/mentions.ts` ; dans le store, `queues` et ses actions ; `thread/QueueTray.tsx`, `thread/Attachments.tsx`, `thread/Mentions.tsx`.
- **Preuve d'envoi** : `harness_journal` (`turn.queued_by_user`, 200 derniers) et `idempotencyKeyDigest`. Une charge tronquée sans la clé, ou une lecture pleine, ne prouvent rien : le message reste incertain.
- **Refus** : toute erreur d'envoi rend d'abord le message incertain, puis le journal tranche. S'il ne porte pas la clé et que le harness a répondu sur le même lien, c'est un refus : le message attend de nouveau, la file est suspendue, sa raison est affichée. « La tâche travaille déjà » (rien au journal) le remet en attente sans suspendre. « La clé a déjà servi pour une autre demande » prouve l'admission.
- **Écarts** :
  - « Modifier » ne réserve pas la place du message : il revient au brouillon, puis repart en fin de file sous une nouvelle clé.
  - Le premier message d'une nouvelle session (`harness_start`, sans clé d'idempotence au contrat) ne passe pas par la file. Son brouillon n'est vidé qu'après la réponse.
  - « Envoyer maintenant » pendant un tour arrête ce tour ; le reste de la file continue ensuite.
  - Archiver suspend la file de la session ; rien ne part hors de vue.
  - « Renvoyer » est aussi offert pour un message incertain : la même clé interdit au harness de l'admettre deux fois.
  - `/modèle` ouvre le sélecteur. `/défaut`, libellé « Mode normal », rend le mode des réglages (« Demander » s'il est Plan). `/plan` n'est offert que si le modèle propose Plan ; ailleurs, le refus du harness est affiché tel quel.
  - Le mock simule la clé d'idempotence, le journal `turn.queued_by_user`, les limites et les chemins des pièces jointes. Son refus pendant un tour reprend le texte du harness.

## Réalisé : Lire et démarrer (L1 à L5)

- **Fichiers** : `thread/rows.ts` (`groupTurns`, `foldOwners`, `VIRTUALIZE_AFTER`), `thread/Timeline.tsx`, `thread/WorkGroup.tsx` (replis pilotés par le fil), `thread/find.ts` et `thread/FindBar.tsx` (recherche), `thread/nav.ts` (demandes du clavier, saut de tour), `commands/builtin.ts` (Ctrl+F, Alt+Page préc./suiv.), `thread/changes.ts` et `thread/ChangesCard.tsx`, `crates/inser-agents/src/new_session.rs` et `crates/inser-agents-shell/src/quick_start.rs`, `thread/trust.ts` et `thread/TrustDock.tsx`, `thread/contextUsage.ts` et `thread/ContextChip.tsx` ; au contrat `FolderReason`, `FolderKind` et `kinds` de `harness_journal` ; `NewTaskDialog.tsx` et l'état `creating` supprimés.
- **Long fil** : ce qui est ouvert (replis de tours, groupes, étapes) vit dans le fil, plus dans chaque groupe. Au-delà de 16 tours, un élément mesuré par tour (@tanstack/react-virtual, 320 px supposés, deux tours de marge), et le fil le reste jusqu'à ce qu'il soit démonté. Collé en bas : inchangé (fin du défilement à chaque rendu et à chaque changement de hauteur).
- **Recherche** : le texte source des blocs (message, texte, raisonnement, en-tête, entrée, sortie), compté sans chevauchement ; l'occurrence courante est gardée quand le fil bouge. Pour la montrer : ouvrir repli, groupe et étape, amener le tour (sa place estimée s'il n'est pas monté), puis corriger pendant quelques images. Surlignage par l'API CSS Custom Highlight (`::highlight(th-find)`), sans toucher au rendu.
- **Saut de tour** : de message de l'utilisateur en message (16 px sous le haut du fil), puis le bout, qui recolle le fil.
- **Écarts** :
  - Le Markdown rendu peut montrer moins d'occurrences que son texte source : la dernière visible du bloc est surlignée. L'en-tête d'un outil est cherché sous son libellé de tour fini.
  - Pas d'espace ajouté sous un dernier tour trop court pour monter en haut : le saut retient où il a mené, et « précédent » repart de là.
  - La carte des changements ne s'affiche pas sans fichier modifié ni avant que `harness_changes` soit prêt. Un fichier ou « Ouvrir les changements » ouvre l'onglet Changements du panneau de contexte sur ce fichier (`showChanges`).
  - Le projet (ou « Sans projet ») se choisit dans la puce du projet ; la liste « Projets récents » a été retirée le 2026-11-30. Un dossier disparu bloque l'envoi ; on en choisit un autre dans la puce.
  - À l'envoi, le placement annoncé est relu (`placementHolds`) : un changement refuse le démarrage, le brouillon reste et la ligne relit le dossier.
  - Confiance : réponse de portée « once », erreur en notification. Le mock ne pose pas de carte de confiance.
  - Contexte : relu à l'ouverture d'une session au repos et à chaque fin de tour (64 derniers événements des types du moteur), sans filtrer l'incarnation courante de la tâche comme Codescape. Le mock journalise un relevé par tour fini ; un chemin dont un dossier s'appelle `absent` y simule un dossier disparu.
