# Spec - Objectifs, sous-agents et missions

> **Nom du harness.** Document écrit quand le harness s'appelait termorcharness (RPC 1 et 2) : ces mentions sont historiques. Le harness actuel est orcharness (`makescape/orcharness`, daemon `orcharness-kerneld`, RPC 4). Voir le [README](../../../README.md#orcharness-en-développement).

- **Slug :** objectifs-sous-agents
- **Date :** 2026-11-30
- **Statut :** Approuvée le 2026-11-30
- **Référence :** `makescape/codescape` (`thread/goal_card.rs`, `thread/agents.rs`, `thread/mission.rs`), lu au dépôt ; harness installé : termorcharness 0.2.4

## Contexte

Le mode Agents d'inser a toute l'interface de Codescape (voir [interface-codescape](../interface-codescape/spec.md)), sauf trois éléments laissés de côté : la carte d'objectif `/goal`, l'affichage des sous-agents et l'inspecteur de mission. Le harness installé les permet tous, mais les objectifs et l'assemblage des missions dépendent de drapeaux éteints par défaut qui ne se règlent pas depuis l'application.

## User stories

- **US-1** - En tant que développeur, je veux **donner un objectif durable** à une session, pour que l'agent continue de lui-même jusqu'à l'atteindre, dans des limites que je vois.
- **US-2** - En tant que développeur, je veux **voir les sous-agents** qu'une session lance, pour savoir qui travaille, sur quoi, et ce qu'il a rendu.
- **US-3** - En tant que développeur, je veux **suivre une mission** répartie entre travailleurs et en assembler le résultat, sans quitter la session qui la coordonne.

## Parcours

```mermaid
flowchart TD
    start(["Session ouverte"]) --> slash{"/goal disponible ?"}
    slash -- "non : drapeau éteint (AC-1.1)" --> why["Raison affichée, lien vers Développement"]
    slash -- "oui" --> confirm["Confirmation : limites et quota (AC-1.2)"]
    confirm --> card["Carte d'objectif dans le fil (AC-1.3)"]
    card -- "pause, reprise, effacement (AC-1.4)" --> card
    card -- "atteint, bloqué, limite" --> done["État final sur la carte"]
    start -- "le modèle délègue" --> subs["Ligne des sous-agents (AC-2.1)"]
    subs -- "clic" --> list["Onglet Agents : liste et fiche (AC-2.2)"]
    start -- "travailleurs activés (AC-3.1)" --> plan["Ligne « Plan de la mission » (AC-3.2)"]
    plan -- "clic" --> insp["Inspecteur : tâches et états (AC-3.3)"]
    insp -- "toutes acceptées" --> asm{"Assembler ? (AC-3.4)"}
    asm -- "confirmé" --> changes["Onglet Changements"]
    asm -- "refus du harness" --> err["Refus tel quel, « Réessayer »"]
```

## Critères d'acceptation

### Lot A - Objectif (US-1)

- **AC-1.1** - `/goal` figure dans le menu `/` seulement si le harness annonce les objectifs ; sinon la commande dit pourquoi et mène à la page Développement. Jamais en mode Plan.
- **AC-1.2** - Le premier objectif d'une session demande une confirmation qui montre les limites (relances, durée) et rappelle que chaque relance consomme du quota.
- **AC-1.3** - Le message `/goal …` devient une carte : objectif, état (En cours, En pause, Bloqué, Limite atteinte, Atteint, En erreur, Effacé), relances et durée, raison.
- **AC-1.4** - Mettre en pause, reprendre et effacer depuis la carte ou par `/goal pause|reprendre|effacer` ; un refus du harness est affiché tel quel.

### Lot B - Sous-agents (US-2)

- **AC-2.1** - Les sous-agents d'un même appel sont regroupés : une ligne, ou un lot repliable « N sous-agents » avec leurs moteurs et « k en cours · j en échec ».
- **AC-2.2** - Un onglet « Agents » de la colonne de droite liste les sous-agents en cours et précédents ; une fiche montre consigne, code, sortie et résultat.
- **AC-2.3** - Un sous-agent resté « en cours » après l'arrêt ou l'échec du tour passe en « Incident ».

### Lot C - Missions (US-3)

- **AC-3.1** - Un réglage « Travailleurs » (éteint par défaut) permet aux nouvelles sessions en worktree de lancer des travailleurs ; il annonce le coût en quota.
- **AC-3.2** - Un plan ou un travailleur lancé devient une ligne cliquable avec son avancement (« a/n terminées », En échec…).
- **AC-3.3** - L'inspecteur, onglet de la colonne de droite, montre les tâches du plan, leurs états, dépendances, consignes et derniers messages, et ouvre la session d'un travailleur.
- **AC-3.4** - Quand le harness le permet, « Prévisualiser l'assemblage » puis « Assembler », avec confirmation, écrivent dans le worktree de la session ; rien n'est annoncé réussi sans sa réponse.
- **AC-3.5** - Les demandes d'autorisation d'un travailleur apparaissent aussi dans la session qui coordonne, nommées par le travailleur.

## Hors périmètre

- Pause, reprise et arrêt d'un plan, réveil du coordinateur (absents de Codescape).
- Modifier le harness lui-même.

## Hypothèses

- Les libellés sont réécrits en bon français plutôt que repris tels quels.
- Les essais réels se font sur le dépôt public jetable déjà créé.

## Questions ouvertes

- [x] Drapeaux non réglables : une commande d'inser change `runtime.goal` et `plan.auto-advance` dans `flags.json`, avec confirmation et sauvegarde (2026-11-30).
