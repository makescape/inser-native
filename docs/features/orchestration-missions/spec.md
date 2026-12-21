# Spec - Orchestration de missions vérifiées (vue d'ensemble)

- **Slug :** orchestration-missions
- **Date :** 2026-12-08
- **Statut :** Vue d'ensemble. La spec a été découpée le 2026-12-08 après trois relectures de Codex ; les critères d'acceptation vivent dans les quatre specs listées dans « Découpage ».
- **Périmètre :** harness orcharness et client inser
- **Référence :** voir « Sources » en fin de document.
- **Revérification :** les citations du harness ont été revérifiées le 2026-12-10 contre orcharness 0.4.0 (`6d32bf80`). La relecture de Codex porte sur la version antérieure, écrite contre la 0.2.24 sous l'ancien nom du harness.

## Contexte

### Ce que fait le harness aujourd'hui

Chemins relatifs à `kernel/core/src/`, orcharness 0.4.0 (`6d32bf80`). Ces faits ont été relevés le 2026-12-08 dans la 0.2.23 (`25599fd`) et la 0.2.24 (`30d3fed`), alors nommé termorcharness, puis revérifiés le 2026-12-10 : depuis, le dépôt est devenu un monorepo et les chemins ont changé, mais aucun des comportements décrits ici.

- Cinq outils d'orchestration, en plus de `run_code` : `delegate` (sous-agents en lecture seule, servi avec la capacité `agents`), `spawn_task`, `plan_tasks`, `wait`, `result` (`engine.rs:395-427`, `engine_tools.rs:125-188`). Les quatre derniers demandent `workers`, éteint par défaut (`engine_tools.rs:37-82`, `kernel/host/src/rpc.rs:354-357`).
- Limites par défaut : 4 travailleurs en cours et 8 sessions de travailleur sur la vie du coordinateur, qu'un manifeste peut abaisser ; `wait` est borné à 600 s (`engine_tools.rs:21-24`). Un plan a 8 tâches au plus, moins s'il reste moins de places (`engine_tools.rs:142-149`, `harness/plan/run.rs:263-269`). Un travailleur ne lance pas de travailleur (`harness/workers/spawn.rs:369-380`), mais il peut appeler `delegate`.
- **Le plan n'avance que dans un tour de modèle** : première admission dans `plan_tasks`, les suivantes dans `wait` (`harness/plan/run.rs:190-229`, `harness/workers/status.rs:213-215` et `314-335`). `advance_plans` exige une tâche, un tour et un appel d'outil vivants (`harness/plan/run.rs:305-310`).
- **Aucune relance d'un nœud** : la tentative vaut toujours 1 et son empreinte ne contient que le plan et le nœud (`harness/plan/run.rs:383-394`). Les reprises qui existent portent sur un tour, pas sur un nœud (`harness/turn/mod.rs`).
- **Un tour fini vaut nœud terminé** : hors des états vifs « en cours » et « en échec », la projection lit `turn.finished` sans regarder son résultat (`harness/plan/replay.rs:224-250`).
- **Aucune intégration** : un nœud dépendant reçoit une note de diff de ses prédécesseurs, pas leur code (`harness/plan/run.rs:449-483`).
- **Aucun budget d'ensemble** : chaque travailleur reçoit une copie du budget du coordinateur (`harness/workers/spawn.rs:222-223`). Le plafond en dollars ne s'applique pas tant qu'un modèle utilisé n'a pas de prix (`harness/budget/spend.rs:76-113`).
- **Aucune vérification par nœud** : la revue programmable porte sur le tour d'une tâche, derrière `runtime.verify`, éteint (`harness/runtime/review.rs:9-61`, `flags.rs:158-159`). `/goal` sait déjà lancer des commandes de contrôle déclarées dans des jobs sandboxés (`harness/goal/checks.rs:60-103`).
- Points forts déjà là : journal SQLite, intention écrite avant chaque lancement d'un nœud de plan, adoption d'une tâche créée avant un crash, taint sur les résultats, worktree par travailleur, application au projet par patch avec intention et réconciliation (qui peut conclure à un état incertain, `harness/apply.rs:312-383`).

Le 2026-12-01, la branche `chore/slim-harness` a retiré la messagerie entre agents, les réveils du coordinateur, la boucle de revue de coordination, l'avance automatique du plan, l'assemblage et le budget partagé (commits `64b3bb6`, `8264037`, `dfb4f42`, lus dans l'historique du serveur ; retraits décrits dans `docs/agents/workers.md`). Les travailleurs sont gelés depuis le 2026-11-12 en attendant le banc décisif. Aucun verdict comparatif n'est publié : `tools/bench/decisive/orchestration-comparison.md` ne garde qu'un relevé mécanique du 2026-11-15, dont la ligne du harness portait sur un assemblage retiré depuis.

### Ce que fait le client aujourd'hui

inser affiche les sous-agents groupés, l'onglet « Agents » et l'onglet « Mission » ([objectifs-sous-agents](../objectifs-sous-agents/spec.md)). Pour un ancien plan automatique, cet onglet propose encore l'assemblage ; pour un plan manuel, il renvoie au drapeau retiré `plan.auto-advance` (`crates/inser-agents-ui/src/review/mission_tab.rs:328-345`). L'assemblage appelle `harness_plan_assembly` (`crates/inser-agents/src/harness/client.rs:348-355`), qu'orcharness 0.4.0 refuse toujours comme méthode inconnue, avec le message anglais « unknown method » (`kernel/host/src/rpc.rs:674` et `2965-2973`). Tant que les méthodes du harness ne sont pas connues, le client les tient pour offertes (`crates/inser-agents/src/store/mod.rs:534-539`).

### Ce que fait le marché

Observations datées, tirées des versions citées dans « Sources » ; « non établi » veut dire que la source lue ne le dit pas.

| Outil | Avance du plan | Vérification | Intégration du code | Budget | Après une panne | Imbrication |
|---|---|---|---|---|---|---|
| Grok Build | Notification de fin, réveil automatique | Schéma de sortie (1 correction), `/goal` avec relecture indépendante | Worktree conservé, application manuelle | Nombre d'agents par workflow, tokens pour `/goal` | Run interrompu non repris | 1 ou 5 selon le build |
| Orca | Réveil par le runtime, sondage interdit | Preuve nommée dans la consigne, portes de décision | Branche puis PR | Non établi | Identité par tentative, coupe-circuit à 3 échecs, vivacité à 3 états | 4, relevable par l'humain seul |
| Pine | Le daemon relance le lead tant qu'il reste des tâches | Juge par tâche, vérificateur final neuf ; finit après 2 échecs | Fusion manuelle | Pas de plafond de coût | Tâche en cours passée en échec | Sous-agents feuilles |
| Orchestrator | CI, revue et conflits renvoyés au travailleur propriétaire | Relecteur adversarial borné par des délais | Par PR, bases empilées | Non établi | Hôtes détachés, rejeu des consignes | 1 |
| Paseo | Messages entre agents | Recettes, comité de deux fournisseurs | Manuelle | Non établi | Optionnelle, sans garantie | Parent et enfant |
| Paradev | Lecture des terminaux par le coordinateur | Bloc de fin avec preuves, reprise en main explicite | « does not merge worker branches » | Non établi | Terminaux persistants | Non précisé |
| orcharness 0.4.0 | Dans un tour de modèle | Aucune par nœud | Aucune (retirée) | Par travailleur, sans agrégat | Journal et intentions, aucune relance de nœud | 1 |

### Constat

Dans les versions lues, la coordination vit surtout dans une consigne ou un skill, et trois choses restent à la charge de l'humain :

1. **Intégrer** les branches des travailleurs en un seul changement testé.
2. **Refuser** un résultat non vérifié : Pine termine après deux vérifications échouées, Orca compte des tests rouges comme une réussite assortie de remarques.
3. **Plafonner le coût** d'une mission entière.

orcharness a déjà la base (journal, intentions, taint, budgets par tâche, jobs sandboxés). L'objectif est de mettre ces trois garanties dans le code du harness, et de ne les allumer que si le banc les prouve.

## User stories

- **US-1** - En tant que développeur, je veux **valider un plan** dont chaque tâche dit ce qui prouvera qu'elle est finie, pour savoir ce qui va être fait et à quel coût avant de lancer.
- **US-2** - En tant que développeur, je veux que **la mission avance seule** et ne me sollicite que pour une décision, pour ne pas surveiller des agents.
- **US-3** - En tant que développeur, je veux que **chaque tâche soit vérifiée** par autre chose que l'agent qui l'a faite, pour ne pas relire moi-même un travail annoncé réussi.
- **US-4** - En tant que développeur, je veux **recevoir un seul changement intégré et testé**, pour ne pas fusionner des worktrees à la main.
- **US-5** - En tant que développeur, je veux **fixer un plafond de coût et de durée** à la mission, pour qu'elle ne dépense pas plus que prévu.
- **US-6** - En tant que développeur, je veux qu'une **panne ne perde ni ne double** le travail, pour pouvoir reprendre après un redémarrage.
- **US-7** - En tant que développeur, je veux **voir et piloter** la mission depuis inser, pour intervenir sur une tâche ou la reprendre à la main sans tout arrêter.
- **US-8** - En tant que propriétaire du harness, je veux **une mesure** de chaque mécanisme, pour n'allumer que ce qui fait mieux que le travail en solo.

## Schéma d'ensemble

Qui décide quoi : le modèle coordinateur découpe et rédige les consignes ; le moteur de mission, du code qui tourne dans le daemon sans tour de modèle, admet, vérifie, intègre et compte.

```
  ┌──────────────────────────── inser (client) ─────────────────────────────┐
  │                                                                         │
  │   Fil du coordinateur      Onglet « Mission »        Notifications      │
  │   validation du plan       nœuds, coût, verdicts     « à vous », fini   │
  │                                                                         │
  └──────────────────┬──────────────────────────────────▲───────────────────┘
                     │  RPC                             │  événements
                     v                                  │  du journal
  ┌──────────────────────────── orcharness ─────────────┴───────────────────┐
  │                                                                         │
  │   Coordinateur (modèle)                                                 │
  │   découpe, rédige les consignes, répond aux questions                   │
  │        │                                   ^                            │
  │        │  plan_tasks, answer               │  tour de décision :        │
  │        v                                   │  identifiants, états       │
  │   ┌─────────────────── Moteur de mission (code) ──────────────────┐     │
  │   │                                                               │     │
  │   │   Plan  ->  Admission    ->  Vérification  ->  Intégration    │     │
  │   │   (DAG)     places,          checks,           candidat,      │     │
  │   │             enveloppe        relecteur         checks         │     │
  │   │                                                               │     │
  │   └───────┬───────────────┬───────────────┬────────────────┬──────┘     │
  │           │               │               │                │            │
  │           v               v               v                v            │
  │   Journal SQLite     Travailleurs     Relecteur        Worktree         │
  │   faits,             worktrees        session neuve,   candidat         │
  │   intentions         w1 .. wn         lecture seule    (base + nœuds)   │
  │                                                                         │
  └────────────────────────────────────────────────────────────┬────────────┘
                                                               │
                                  « Appliquer au projet »,     │
                                  confirmé par l'utilisateur   │
                                                               v
                                                            Projet
```

Le journal est la seule source de vérité : l'état affiché d'un nœud en est une projection, et le modèle ne peut ni lancer, ni accepter, ni intégrer par lui-même.

## Découpage

Chaque spec tient debout avec celles qui la précèdent, et se mesure à part sur le banc.

| Spec | Ce qu'elle garantit | User stories | Statut |
|---|---|---|---|
| [Socle](spec-socle.md) | Un plan approuvé avance seul, chaque tentative est identifiable, un arrêt ou une panne ne perd ni ne double le travail | US-1, US-2, US-6, US-7, US-8 | Proposée, à relire |
| [Vérification](spec-verification.md) | Un rendu n'est accepté que sur preuves | US-3 | Brouillon |
| [Intégration](spec-integration.md) | Un seul changement, posé et testé par le harness | US-4 | Brouillon |
| [Enveloppe](spec-enveloppe.md) | Un plafond de coût et de durée pour la mission entière | US-5 | Brouillon |

Avec le socle seul, le coordinateur assemble encore à la main et rien n'est vérifié : c'est le comportement d'aujourd'hui, rendu durable. Les trois garanties du constat arrivent avec les specs suivantes.

## Hors périmètre

- La messagerie libre entre agents (Grok Build, Orca et Paseo en ont une ; le harness l'a retirée le 2026-12-01).
- Une imbrication de plus d'un niveau de travailleurs.
- Des travailleurs sur une autre machine que leur coordinateur.
- Des workflows écrits en script, comme ceux de Grok Build.
- Les agents cloud et le pilotage depuis un téléphone.
- Toute fusion, tout push et toute PR automatiques.

## Questions ouvertes

- [x] Avance du plan sans tour de modèle, retirée le 2026-12-01 : accord donné le 2026-12-08 pour la spécifier dans le socle.
- [ ] Assemblage et budget partagé, retirés le même jour : à décider avec les specs [intégration](spec-integration.md) et [enveloppe](spec-enveloppe.md).

## Relecture

Codex a relu trois fois, le 2026-12-08, la version d'un seul tenant ; les trois fois, il l'a jugée non approuvable ([texte des passes](../../reviews/2026-12-08-codex-spec-orchestration-missions.md)). Son premier reproche, deux passes de suite : le socle ne tenait pas debout sans les lots suivants. Le découpage y répond.

- Les lots 0, A, B, F et G ont été réécrits dans le [socle](spec-socle.md), sur des faits relus dans le code de la 0.2.24. Il traite les cinq blocages de la troisième passe : socle autonome, tableau des transitions complet, états de la mission sans trou, preuve d'arrêt, règle de verdict du banc.
- Les lots C, D et E sont repris tels quels dans leurs brouillons, avec les points que la relecture laisse ouverts.

## Sources

Versions épinglées :

- orcharness 0.4.0, commit `6d32bf80`, relu le 2026-12-10 : code, `docs/agents/`, `tools/bench/decisive/README.md` (règle H3, lignes 43-55). Première lecture le 2026-12-08 en 0.2.23 (`25599fd`) et en 0.2.24 (`30d3fed`), sous l'ancien nom.
- Grok Build 1.0.104 : `~/.grok/docs/user-guide/` (04, 05, 14, 16, 17, 19, 20, 23, 26) et chaînes du binaire installé ; essai réel du 2026-12-08 sur le build natif (9 runs en mode `-p`, dépôt jetable), qui confirme la profondeur 1, le worktree conservé sans réapplication et un usage du flux qui ne compte pas les sous-agents.
- Pine, commit `24ee263` : <https://github.com/pmndre/pine> (`src/swarm.ts`, `src/boards.ts`, `src/tools.ts`, `src/worktrees.ts`).

Branche principale lue le 2026-12-08, version publiée entre parenthèses :

- Orca (1.4.299) : <https://github.com/stablyai/orca> (`docs/site/content/docs/cli/orchestration.mdx`, `skill-guides/orchestration.md`).
- Orchestrator (0.15) : <https://github.com/OrchestratorInc/agent-orchestrator> (`docs/architecture.md`, `backend/internal/session_manager/prompt.go`).
- Paseo (0.20.2) : <https://github.com/getpaseo/paseo> (`docs/architecture.md`, `public-docs/orchestration.md`, `skills/paseo-committee/SKILL.md`).
- Paradev (2.0.16) : <https://github.com/ParadevAI/Paradev> (`plugins/paradev/skills/orchestrate/SKILL.md`).
