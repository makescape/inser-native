# Conception - Lot 1 : châssis

> **Nom du harness.** Document écrit quand le harness s'appelait termorcharness (daemon `termorcharnessd`, RPC 1 et 2) : ces mentions sont historiques. Le harness actuel est orcharness (`makescape/orcharness`, daemon `orcharness-kerneld`, RPC 4). Voir le [README](../../../README.md#orcharness-en-développement).

> **inser natif.** Document écrit pour l'app d'origine (Tauri 2 + React 19), gardé pour l'historique des choix ; le comportement décrit reste la référence. Les chemins `src/…` sont remplacés par leur module Rust ; les autres noms `.ts` / `.tsx` se retrouvent dans la table de correspondance de [docs/README.md](../../README.md). Équivalences : CodeMirror → éditeur de gpui-kit (tree-sitter) ; xterm.js → `alacritty_terminal` (`inser-terminal`) ; `localStorage` / IndexedDB → fichiers JSON du dossier de données ; commandes Tauri (`invoke`, `Channel`) → appels directs à `inser-core` ; `inser.harness` / `inser.mock.*` → `INSER_HARNESS=mock`.

- **Spec :** [spec.md](spec.md), AC-1.1 à AC-1.6
- **Date :** 2026-11-30
- **Statut :** Approuvée le 2026-11-30

## Ce qui change à l'écran

| Zone | Aujourd'hui | Après le lot 1 |
|---|---|---|
| Barre de titre, gauche | logo, barre latérale, précédent, suivant | **+ logo du moteur et titre** de la session du volet actif (ou « Board », « Réglages », « Nouvelle session ») |
| Barre de titre, droite | disposition, « + Session », cloche factice, panneau | **état du harness** s'il n'est pas prêt, **un compteur par compte**, **Approbations** avec compte, disposition, panneau |
| Barre latérale, haut | Rechercher, Board, Automatisations, Artefacts, Usage | **Nouvelle session**, Board, Rechercher (branché au lot 2). Les trois boutons factices disparaissent |
| Barre latérale, liste | arbre projets › sessions | **liste plate de cartes** : projet et état ou âge, puis titre et moteur |
| Pied | jauge du LLM suivi, réglages | réglages seuls |
| Largeurs | 272 et 400 px fixes | redimensionnables (224–360, défaut 263 ; 320–960, défaut 400) |
| Messages | une erreur à la fois, au centre | pile de 3 en bas à droite, tons et actions |

Inchangé : mode Editor, volets divisés, Board, fil, compositeur, thème graphite.

## Architecture

```mermaid
flowchart LR
    daemon["termorcharnessd"] -- "stdout fermé" --> rust["daemon.rs [modifié]"]
    rust -- "événement harnessLost" --> client["harness/tauri.ts [modifié]"]
    client -- "subscribe(onUpdate, onLost)" --> store["store.ts [modifié] : link, usage"]
    store -- "link" --> bar["AgentsTitleBar [modifié]"]
    store -- "usage par compte" --> meters["UsageMeters.tsx [nouveau]"]
    store -- "tâches, cartes, logs" --> list["SessionList.tsx [nouveau]"]
    store -- "fail()" --> toasts["toasts.ts + Toaster.tsx [nouveaux]"]
    meters --> bar
    list --> side["AgentsSidebar.tsx [modifié]"]
    handle["ResizeHandle.tsx [nouveau]"] --> view["AgentsView.tsx [modifié]"]
    classDef new fill:#d4f8d4,stroke:#2e7d32,color:#000
    class meters,list,toasts,handle new
```

## Solution

### Barre de titre (AC-1.1)

`shell/TitleBar.tsx` (`AgentsTitleBar`) : titre pris de `useTitles()` pour le volet actif, logo par `ProviderIcon`. **Approbations** remplace la cloche : compte les sessions à l'état `needs` ; un clic ouvre la plus ancienne qui attend, puis la suivante (la page dédiée vient au lot 5).

### Liste des sessions (AC-1.2)

`crates/inser-agents-shell/src/session_list.rs` remplace `TaskTree`. Tri par dernière activité : `tsMs` de la dernière entrée du transcript (déjà chargé à la connexion), sinon la date de création. La fonction de tri est pure, dans `derive.ts`. Clic : ouvre ; Alt+clic : à côté ; flèches, Origine, Fin, Entrée au clavier ; numéro de volet gardé en vue divisée.

### Compteurs d'usage (AC-1.3, AC-1.5)

- Le store lit les comptes : pour chaque moteur à comptes, `engineAccounts` puis `account` ; doublons (`duplicateOf`), comptes déconnectés, clés d'API et moteurs sans forfait n'ont pas de compteur.
- Réutilise `usage` et `loadUsage` (une lecture à la fois par fournisseur), relecture toutes les 10 min et en fin de tour pour le compte de la session.
- Un compteur montre la **plus consommée de toutes les fenêtres** du compte, ambre dès 75 %, rouge dès 90 %. Un clic ouvre le détail actuel (popover), en attendant la page du lot 5.
- La logique « LLM suivi » écrite ce matin (`trackedLlm`, `draftLlm`, `usageWatch`) est **supprimée**.

### État du harness (AC-1.5)

```mermaid
sequenceDiagram
    participant D as termorcharnessd
    participant R as daemon.rs
    participant S as store.ts
    participant T as AgentsTitleBar
    S->>R: subscribe
    alt refus ou paquet absent
        R-->>S: erreur
        S->>T: link = lost (raison)
    else prêt
        R-->>S: snapshot
        S->>T: link = ready, compteurs lus
        D--xR: le processus s'arrête
        R-->>S: harnessLost
        S->>T: link = lost, compteurs retirés
    end
    T->>S: clic « Relancer »
    S->>R: subscribe (le daemon redémarre)
```

Côté Rust, une seule addition : à la fin de la boucle de lecture de `daemon.rs`, un événement `harnessLost` est envoyé à l'abonné. `contract.ts` ne change pas : l'événement est propre à inser, filtré dans `crates/inser-agents/src/harness/core.rs` ; le mock gagne une méthode pour le simuler.

### Largeurs (AC-1.4)

`crates/inser-agents-ui/src/widgets/resize_handle.rs` : glisser, double-clic (valeur par défaut), flèches au clavier, `role="separator"`. Largeurs ajoutées à l'écran gardé (`inser.agents.screen`, revalidées à la lecture). La colonne de droite laisse au fil au moins 360 px.

### Notifications (AC-1.6)

`toasts.ts` (store pur, testé) : 3 au plus, info et succès 4 s, avertissement 6 s, erreur 8 s, 6 s au moins avec une action, pause au survol ou au focus. Il remplace `error` / `ErrorToast`. Premiers usages : erreurs du client, avertissement du paquet harness, harness perdu avec « Relancer ».

## Fichiers touchés

`crates/inser-app/src/shell/title_bar.rs` ; `crates/inser-agents*/` : `crates/inser-agents-shell/src/view.rs`, `crates/inser-agents-shell/src/sidebar.rs`, `crates/inser-agents-shell/src/context_panel.rs`, `crates/inser-agents-shell/src/quick_start.rs`, `store.ts`, `usage.ts`, `derive.ts`, `harness/{client,tauri,mock}.ts` et leurs tests ; `UsageGauge.tsx` devient `crates/inser-agents-shell/src/usage_meters.rs` ; nouveaux `crates/inser-agents-shell/src/session_list.rs`, `toasts.ts`, `crates/inser-agents-ui/src/widgets/toaster.rs`, `crates/inser-agents-ui/src/widgets/resize_handle.rs` ; `crates/inser-core/src/harness/daemon.rs` ; `DESIGN.md` (section Mode Agents).

## Alternatives écartées

- **Interroger `harness_package` à intervalle** pour connaître l'état : cette commande relance le daemon mort, l'arrêt ne se verrait jamais.
- **Garder l'arbre à côté de la liste** (bascule) : deux listes à maintenir, contraire à la demande.
- **Reprendre les thèmes dès maintenant** : prévu au lot 5, il toucherait tous les écrans à la fois.

## Risques

| Risque | Parade |
|---|---|
| Barre de titre trop chargée sur une fenêtre étroite | le titre se tronque, les compteurs défilent, le sélecteur de mode reste centré tant qu'il y a la place |
| Lire un compte Claude lance un processus | lectures en série par fournisseur, 10 min entre deux relectures |
| Arbre retiré : regroupement par projet perdu | chaque carte nomme son projet ; le filtre arrive au lot 2 |
| Événement d'arrêt d'un ancien daemon reçu après relance | ignoré par la génération de connexion du store |

## Précisions de l'implémentation

Points que la conception ne tranchait pas, réglés au plus simple :

- **Arrêt du daemon** : `daemon.rs` envoie `harnessLost` *avant* de se dire mort (`alive = false`) ; aucun nouveau daemon ne peut donc démarrer, ni son abonné s'inscrire, avant que l'arrêt parte vers la fenêtre abonnée à l'ancien. La génération du store écarte en plus l'arrêt d'une connexion abandonnée.
- **Lien perdu** : les tâches restent affichées ; « Relancer » (barre de titre et notification) réabonne, ce qui relance le daemon. Un arrêt pendant l'abonnement reste « perdu ».
- **Avertissement du paquet** : lu par `harness_package` une fois le snapshot reçu, avec le vrai harness seulement (le daemon tourne alors : la commande ne relance rien).
- **Compteurs** : un compteur s'affiche une fois son compte lu (pas de squelette) ; une lecture des comptes dans les Réglages met aussi à jour le compteur du compte. Le nom du compte n'est ajouté au fournisseur que si le moteur en a plusieurs.
- **Panneau de contexte** : la largeur choisie vaut aussi en vue divisée (l'ancien 340 px en split disparaît) ; sur une fenêtre trop étroite pour 320 px de panneau et 360 px de fil, le panneau garde son minimum.
- **Approbations** : toujours visible, grisé sans attente ; icône et compte seuls (avec le libellé, un compteur sortait du cadre à 1280 px).
- **Compteurs déplacés** : compteurs d'usage déplacés au pied de la barre latérale (à gauche de la roue des réglages) le 2026-11-30 à la demande de l'utilisateur ; leur détail s'ouvre vers le haut. L'état du harness reste dans la barre de titre.
- **Approbations retiré** : bouton retiré de la barre de titre le 2026-11-30 à la demande de l'utilisateur (avec ou sans attente) ; les sessions qui attendent restent signalées par « Attend » dans la liste et le compteur du Board.
- **Après « Relancer »** : `epoch` (store) change quand l'abonnement est prêt et sert de clé à la vue, pour que chaque écran relise ce que la relance a oublié ; sans cela, le panneau Changements restait sur « Chargement ». Au même moment, les lectures à la demande sont oubliées (`unread`) : faites pendant la connexion, elles sont refusées par le vrai harness et leur erreur restait en cache.

## Vérification

`bun run test`, `bun run build`, `cargo test` (harness) ; affichage sur harness simulé dans le navigateur intégré ; puis l'application réelle pilotée par `mcp-app-desktop` (sans contrôle du PC), en lecture seule sur les comptes.
