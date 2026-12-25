# Plusieurs sous-agents dans un même fil

Lot 05 · DEV-INS-21 · [Spécification](features/parite-agents/005-orchestration/spec.md) · [Arrêter un seul sous-agent (US27)](features/parite-agents/005-orchestration/spec.md#us27) · [Rattacher un hôte distant (US44)](features/parite-agents/008-distance-partage/spec.md#us44)

Quand l’agent délègue, chaque appel `delegate` remplace sa ligne d’outil dans le fil par celle de ses sous-agents. Sous Bash, Codex et Claude Code lancent leurs propres sous-agents, dix à la fois au plus, et le fil les montre de la même façon. Sous Bash comme sous le Kernel, tout moteur peut confier du travail à n’importe quel autre moteur installé et connecté : demandez « fais relire par Codex et par Grok », en nommant un modèle si besoin. Les enfants d’un même appel peuvent tourner sur des moteurs différents, [agents ACP](reference.fr.md#agents-acp) compris. Chacun garde un statut, une durée et une fiche qui lui appartiennent.

## Ce que l’on voit

**Dans la barre latérale**, le moteur principal du fil est au premier plan. Les moteurs distincts déclarés par les sous-agents du dernier tour s’ajoutent dans l’ordre des départs. On voit jusqu’à trois logos en tout, puis « +N » s’il en reste. L’aide et la description accessible détaillent la répartition. Le nombre à côté du robot compte les enfants en cours, même si plusieurs utilisent le même moteur. Il disparaît quand tous se sont arrêtés. Le sélecteur d’envoi conserve le moteur auquel on s’adresse.

Les logos des participants restent visibles à la fin du tour. Un tour suivant sans délégation revient au seul moteur principal. Les groupes des tours antérieurs restent consultables dans le fil. Un moteur absent du journal ne reçoit aucun logo inventé. Sans journal local ou après un changement de profil, la ligne attend les données de cette session avant de montrer ses participants.

**Chaque enfant** occupe une ligne du journal, visible d’emblée, comme dans T3 Code. Elle montre le logo du moteur, le nom de l’enfant (son titre, sinon « moteur · rôle »), sa dernière activité puis son rapport, sa durée qui défile tant qu’il travaille, et son état : en cours, terminé, en échec ou interrompu. L’info-bulle donne le moteur, le modèle et l’état en toutes lettres. Un clic ouvre sa fiche.

**Au-delà de trois enfants**, les suivants sont derrière « Afficher N de plus ». Ceux qui travaillent passent d’abord. Un échec ou un arrêt reste toujours visible. Des appels qui se suivent sans message ni commande entre eux font une seule liste, même quand le modèle répartit ses enfants en plusieurs appels (le Kernel en prend dix par appel au plus).

**Pendant l’attente**, « Attend N sous-agents » remplace « Réflexion » au bas du fil.

**Deux enfants de même nom** sont distingués sur chaque ligne par l’identifiant de l’enfant (« Recherche · d5-1 », « Recherche · d5-2 »). Dans l’onglet Agents, elle ajoute aussi le tour.

Dans l’**onglet Agents**, les enfants en cours précèdent les enfants terminés, chacun avec son tour. Les travailleurs ont leur propre session et sont listés ensuite. La fiche d’un enfant indique son moteur, « Lecture seule » sous le Kernel, son statut, sa durée, son parent et ses étapes.

## Identité et actions ciblées

Un enfant est identifié par la session parente, le tour de son départ, l’appel `delegate` qui l’a lancé et son identifiant d’agent. Le nom n’entre jamais dans cette identité.

- Un clic sur une ligne ouvre la fiche de cet enfant, avec son id et son tour.
- L’arrêt ciblé (US27) envoie `taskId`, `expectedTurn` et `agentId` de ce seul enfant. « Interrompu » n’apparaît que sur lui, et les décomptes du groupe suivent. Arrêter un enfant déjà fini est refusé sans appel. Aucun repli vers `harness_interrupt`, `harness_stop` ni la fermeture du fil.
- Le même id relancé dans un autre tour reste un autre enfant.

## Journal relu, doublons et désordre

Ces règles sont appliquées par la dérivation pure (`crates/inser-agents/src/thread/agents.rs`).

- Relire le fil, ou le recevoir en plusieurs morceaux, produit les mêmes groupes, statuts et durées.
- Un départ relivré pendant que l’enfant travaille le complète (titre, rôle, moteur s’il était supposé) sans remettre à zéro sa durée, son activité ni sa place.
- Après le rapport (`finished`), un rapport relivré ou une activité tardive ne change plus rien. Seul un nouveau départ, c’est-à-dire une relance, repart de zéro.
- Un enfant écrit au journal avant l’appel `delegate` qui le nomme (`<appel>-N`) rejoint quand même son groupe.
- Le moteur vient du journal de l’hôte. S’il manque au départ, l’étape suivante qui le fournit fait foi. Sans aucune indication, le moteur conserve la valeur par défaut `claude`.
- Une session qui ne travaille plus, ou un tour arrêté, interrompu ou en échec, fait passer en « Interrompu » les enfants encore en cours. Un enfant arrêté avant son rapport l’est aussi, « Incident » est réservé aux échecs. Les enfants déjà finis gardent leur statut.

## Modèle et destination

Le journal donne le moteur, le rôle, le titre, les étapes et l’état final de chaque enfant. Quand l’appel de délégation précise un modèle, la ligne indique « demandé » et la fiche affiche « Modèle demandé ». Cette indication décrit le choix formulé par le parent. Le fournisseur peut exécuter un autre modèle.

Inser rapproche la position de l’enfant de son identifiant dans un appel unique du même tour. Il vérifie le moteur et le titre fourni. En cas de doublon ambigu, de moteur supposé ou de tour inconnu, la demande reste masquée. Les consignes et les titres ne servent jamais à deviner un modèle ou un hôte.

Les faits confirmés par une source typée ont priorité. Les tests simulent cette source dans le module de regroupement des sous-agents.

- `ChildFacts::checked(origin, model, destination)`. Le résultat est nettoyé (ANSI et caractères de contrôle retirés, une ligne, 64 caractères au plus). Il vaut `None` si rien ne reste.
- `ChildDestination::SessionHost` (« sur l’hôte de la session ») ou `ChildDestination::host(hostId, libellé)` (« sur Studio »). Un `hostId` vide, avec des espaces ou des caractères de contrôle est refusé.
- `FactOrigin::HostLog` (champ typé du journal de l’hôte) ou `FactOrigin::Attachment` (rattachement `inser.attach/1` qualifié par `hostId`).
- `ChildFactsSource` répond pour une identité exacte. `FactsTable` refuse un enfant sans tour et ne répond pas pour un autre tour, un autre appel ou une autre session.
- `set_child_facts_source(cx, source)` installe la source de l’application. Aucune n’est installée en production.

Quand une source répond, le fil affiche « Claude Code · Opus 5.5 · sur Studio » à côté du nom. L’onglet ajoute « Opus 5.5 · sur Studio » sous le nom, et la fiche « Modèle Opus 5.5 · sur Studio ».

### Raccord minimal restant (hors de ce lot)

1. Une fois que l’hôte les annonce par une capacité découverte, ajouter à `Block::Agent` (`crates/inser-agents/src/harness/contract.rs`), à l’étape `started`, deux champs facultatifs avec `#[serde(default)]` : `model: Option<String>` et `host: Option<{ hostId, label }>`. Les anciens journaux restent lisibles.
2. Construire depuis le journal une source qui appelle `ChildFacts::checked(FactOrigin::HostLog, model, host.map(ChildDestination::host))`, pour l’identité `CohortKey { task_id, turn, call_id }.child(agent_id)`. La source doit relire le journal du store à chaque rendu plutôt que copier une table figée.
3. L’installer une fois au démarrage avec `set_child_facts_source`. Pour un hôte rattaché (US44), utiliser `FactOrigin::Attachment` et le `hostId` du rattachement, jamais un libellé saisi.

En attendant ces champs, Inser peut afficher le moteur et la demande explicite du parent. L’hôte de destination et le modèle effectivement exécuté restent inconnus.

## Limites connues

- Un enfant dont l’appel `delegate` est absent du journal chargé, et qu’aucun appel antérieur du tour ne peut rattacher, n’apparaît pas dans le fil. Il reste visible dans l’onglet Agents.
- « Interrompu » repose sur la confirmation reçue pendant la session de l’application. Après un redémarrage, le journal seul montre un incident (`ok=false`) avec la note d’arrêt de l’hôte.
- Les identifiants d’élément du fil (`agent-<id>`) ne portent pas le tour. Les ids du Kernel (`<appel>-N`) sont uniques par appel.
- Le prix et le modèle réellement facturé ne sont pas affichés ici (voir US31).
- Ce document ne promet ni un modèle donné ni l’exécution sur un hôte distant réel. Le rattachement distant n’a pas de transport en production (voir le [rattachement Agents](rattachement-agents.md)).

## Vérifier

```sh
cargo test --locked --offline -p inser-agents --lib thread::agents
cargo test --locked --offline -p inser-agents-ui --lib review::agents_tab
```

La fixture rendable `crates/inser-agents-ui/src/review/agents_tab/cohort_tests.rs` (`open_fixture`, `journal`, `facts`) reproduit les deux références sans fournisseur. Dans le tour 5 en cours, un groupe fini Codex et Grok (`agents-2:0`) précède un groupe de deux « Recherche » Codex et Claude (`agents-8:0`). Le parent poursuit ensuite et un enfant « Audit distant » tourne sur « Studio » (`agent-d6-1`).
