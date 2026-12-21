# Tâches - Objectifs, sous-agents et missions

> **inser natif.** Document écrit pour l'app d'origine (Tauri 2 + React 19), gardé pour l'historique des choix ; le comportement décrit reste la référence. Les chemins `src/…` sont remplacés par leur module Rust ; les autres noms `.ts` / `.tsx` se retrouvent dans la table de correspondance de [docs/README.md](../../README.md). Équivalences : CodeMirror → éditeur de gpui-kit (tree-sitter) ; xterm.js → `alacritty_terminal` (`inser-terminal`) ; `localStorage` / IndexedDB → fichiers JSON du dossier de données ; commandes Tauri (`invoke`, `Channel`) → appels directs à `inser-core` ; `inser.harness` / `inser.mock.*` → `INSER_HARNESS=mock`.

Spec : [spec.md](spec.md) · Conception : [design.md](design.md)

```mermaid
flowchart LR
    B1["B1 Regroupement des sous-agents"] --> B2["B2 Onglet Agents"]
    B2 --> B3["B3 Incident et mock"]
    B3 --> A1["A1 Commande flags.json"]
    A1 --> A2["A2 /goal et confirmation"]
    A2 --> A3["A3 Carte d'objectif"]
    A3 --> C1["C1 Réglage Travailleurs"]
    C1 --> C2["C2 Lignes et inspecteur"]
    C2 --> C3["C3 Assemblage"]
```

## Lot B - Sous-agents

- [x] **B1** (AC-2.1) : sous-agents regroupés par appel `delegate`, ligne unique ou lot repliable.
- [x] **B2** (AC-2.2) : onglet « Agents » de la colonne de droite, liste et fiche.
- [x] **B3** (AC-2.3) : état « Incident », scénario du mock, documentation.

Cochées sur les tests et le mock ; reste l'essai avec de vraies sessions (design.md, « Découpage »).

## Lot A - Objectif

- [x] **A1** : commande Rust des deux drapeaux non réglables, page Développement.
- [x] **A2** (AC-1.1, AC-1.2) : `/goal`, pastille Objectif, confirmation.
- [x] **A3** (AC-1.3, AC-1.4) : carte, pause, reprise, effacement.

Cochées sur les tests (Rust sur dossier temporaire, mock, DOM) ; reste l'essai avec le vrai harness. Fichiers et écarts : [design.md](design.md), « Réalisé : lot A ».

## Lot C - Missions

- [x] **C1** (AC-3.1) : réglage « Travailleurs ».
- [x] **C2** (AC-3.2, AC-3.3, AC-3.5) : lignes de mission, onglet « Mission », autorisations des travailleurs.
- [x] **C3** (AC-3.4) : prévisualisation et assemblage.

Cochées sur les tests (purs, mock scénarisé, store, DOM) ; reste l'essai avec le vrai harness. Fichiers et écarts : [design.md](design.md), « Réalisé : lot C ».

## Réalisé : lot B

Formats lus au harness installé (tag `v0.2.4` : `harness/agents.rs`, `transcript/projection/harness.rs`, `docs/agents/sub-agents.md`) ; logique portée de Codescape (`thread/agents.rs` et son test, `thread/steps.rs`, inspecteur de `thread/mission.rs`).

| Tâche | Fichiers |
|---|---|
| B1 | `thread/agents.ts` (nouveau, pur) et `agents.test.ts` ; `thread/rows.ts` (ligne `agents`, `buildRows(entries, { busy })`) ; `thread/SubAgents.tsx` (nouveau) ; `thread/Timeline.tsx`, `crates/inser-agents-ui/src/thread/rows_view.rs`, `find.ts` ; `review/SideChat.tsx` (une ligne courte) |
| B2 | `review/AgentsTab.tsx` (nouveau) ; `review/tabs.ts` (onglet `agents`, liste ou fiche) ; `review/open.ts` (`openAgents`) ; `review/home.ts`, `crates/inser-agents-ui/src/review/new_tab.rs` (tuile Agents) ; `crates/inser-agents-shell/src/context_panel.rs` |
| B3 | `thread/agents.ts` (incident) ; `harness/mock.ts` (scénario, `delegateBlocks`, `delegateReport`) et `crates/inser-agents/src/harness/mock/tests/` ; `DESIGN.md` |

Le scénario du mock part d'une consigne qui parle de sous-agents ou de délégation (« Lance des sous-agents pour relire le diff ») : un sous-agent Codex seul, puis un lot de trois (Claude, l'agent déclaré `reviewer` sur Codex, Claude) dont le dernier échoue. Arrêter le tour pendant le lot laisse ses sous-agents en « Incident ».

Écarts à [design.md](design.md) :

- Le regroupement vit dans un module pur à part, `thread/agents.ts`, que `rows.ts` appelle ; un appel `delegate` qui a lancé des sous-agents devient une ligne `agents` hors des groupes d'outils, repliée avec le tour terminé comme le reste du travail. Son rapport (`tool_result`) n'est pas montré dans le fil : les lignes et les fiches le disent. Un appel sans sous-agent (refusé avant tout départ) reste un appel d'outil.
- Un sous-agent est rattaché à son appel par son id (`<appel>-N`, harness/agents.rs), puis, à défaut, comme Codescape, au dernier appel `delegate` fait avant son départ.
- « Incident » couvre comme Codescape un échec rendu par le harness (`ok: false`) et un sous-agent coupé (tâche qui ne travaille plus, notices `turn.failed`, `turn.interrupted`, `task.reopened`) ; « j en échec » compte les deux.
- « Lecture seule » est toujours affiché sur la fiche : le harness lance chaque sous-agent en lecture seule quel que soit le mode, et le transcript ne porte pas d'indicateur.
- L'onglet Agents prend les tokens du fil (`agent-thread`), comme le Chat latéral, pour partager la ligne de sous-agent du fil. Pas de bouton dans la barre de titre (Codescape en a un) : l'onglet s'ouvre par « Nouvel onglet » et par une ligne du fil.
- Le mock ne pose pas de carte pour `delegate` en mode Ask (le harness en pose une).
