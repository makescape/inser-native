# Plan · Déléguer et comparer des solutions

[Spécification](spec.md) · [Étude](research.md) · [Données](data-model.md) · [Contrats](contracts/orchestration.md) · [Tâches](tasks.md) · [Recette](quickstart.md)

## Découpage proposé

D’abord interrompre un enfant sans toucher au parent. Séparer ensuite le suivi des plans et objectifs de la comparaison d’essais indépendants. L’assemblage conditionnel est un chantier d’hôte distinct, il ne bloque pas la comparaison de variantes.

**Premier résultat autonome** — [US27 · Arrêter un seul sous-agent](spec.md#us27). Sur deux enfants et une session autonome, exactement un enfant s’arrête. Zéro arrêt global en cas de refus, de fin concurrente ou de moteur incompatible.

## Conception

Exploiter les volets existants pour deux à quatre sessions. Persister l’identité des essais avant les départs, prouver la base initiale par copie et conserver les résultats observés par tentative. Pour une intégration de contributions complémentaires, demander un protocole portant la version, les prérequis, les plafonds et le résultat matérialisé.

Les [règles communes de développement](../plan.md) s’appliquent à chaque incrément. Les chemins ci-dessous désignent les points d’intégration actuels. Les besoins supplémentaires côté hôte et plateforme figurent dans les contrats.

| US | Appui | Logique ou interface avec l’hôte | Vue ou commande | Tâches |
|---|---|---|---|---|
| [US27](spec.md#us27) | K | [thread/agents.rs](../../../../crates/inser-agents/src/thread/agents.rs) | [review/agents_tab.rs](../../../../crates/inser-agents-ui/src/review/agents_tab.rs) | [T137 à T140](tasks.md#us27) |
| [US28](spec.md#us28) | K+H | [review/missions.rs](../../../../crates/inser-agents/src/review/missions.rs) | [review/mission_tab.rs](../../../../crates/inser-agents-ui/src/review/mission_tab.rs) | [T141 à T144](tasks.md#us28) |
| [US29](spec.md#us29) | K+H | [thread/goals.rs](../../../../crates/inser-agents/src/thread/goals.rs) | [thread/goal_confirm.rs](../../../../crates/inser-agents-ui/src/thread/goal_confirm.rs) | [T145 à T148](tasks.md#us29) |
| [US30](spec.md#us30) | L+H | [new_session.rs](../../../../crates/inser-agents/src/new_session.rs) | [quick_start.rs](../../../../crates/inser-agents-shell/src/quick_start.rs) | [T149 à T153](tasks.md#us30) |
| [US31](spec.md#us31) | L | [review/missions.rs](../../../../crates/inser-agents/src/review/missions.rs) | [session_panes.rs](../../../../crates/inser-agents-shell/src/session_panes.rs) | [T154 à T157](tasks.md#us31) |
| [US32](spec.md#us32) | L+K | [review/missions.rs](../../../../crates/inser-agents/src/review/missions.rs) | [review/review_actions.rs](../../../../crates/inser-agents-ui/src/review/review_actions.rs) | [T158 à T161](tasks.md#us32) |
| [US33](spec.md#us33) | H | [review/missions.rs](../../../../crates/inser-agents/src/review/missions.rs) | [review/mission_tab.rs](../../../../crates/inser-agents-ui/src/review/mission_tab.rs) | [T162 à T166](tasks.md#us33) |

- **K** — contrat déjà décrit par le Kernel, à négocier et à tester.
- **H** — garantie à valider ou à ajouter côté hôte.
- **L** — logique locale dans Inser.

## Activation et retour arrière

Vérifier sur profil sans missions puis sur profil avec capacités séparées. La mise hors service du lancement groupé laisse les tâches consultables et leurs copies intactes. Une fonction absente conserve son diagnostic sans appel à une méthode historique.

## Décision de livraison

Trois essais, une reprise ciblée, une durée connue et un prix absent. L’utilisateur applique B sans perdre A et C. En parallèle, la pause d’un plan reste distincte d’un arrêt global et d’une interruption d’enfant.

Les tâches T134 à T136 établissent le socle. Les tâches T167 à T169 prévoient le scénario `D35-comparer-trois-essais` et les régressions du lot. Les tests proposés restent à exécuter sur l’implémentation.
