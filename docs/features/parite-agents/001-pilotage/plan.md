# Plan · Piloter un tour et reprendre le fil

[Spécification](spec.md) · [Étude](research.md) · [Données](data-model.md) · [Contrats](contracts/pilotage.md) · [Tâches](tasks.md) · [Recette](quickstart.md)

## Découpage proposé

Découvrir les commandes de session au moment de la connexion. Afficher d’abord le guidage dans la file et le compositeur, puis la carte de décision et la réduction au repos. US04 à US06 étendent les chemins existants sans modifier leur comportement par défaut.

**Premier résultat autonome** — [US01 · Guider le tour en cours](spec.md#us01). Sur un tour pilotable et un tour non pilotable, une seule injection est reçue, aucun arrêt et aucun départ supplémentaire ne sont observés.

## Conception

Sur la tâche active, l’identité du tour et le journal gouvernent l’interface. Reprendre le transport RPC et ses types sérialisés. Ne réutiliser ni le bouton d’interruption ni la file de départ pour le guidage. Rendre l’intention persistante avant l’effet et distribuer le résultat entre fenêtres.

Les [règles communes de développement](../plan.md) s’appliquent à chaque incrément. Les chemins ci-dessous désignent les points d’intégration actuels. Les besoins supplémentaires côté hôte et plateforme figurent dans les contrats.

| US | Appui | Logique ou interface avec l’hôte | Vue ou commande | Tâches |
|---|---|---|---|---|
| [US01](spec.md#us01) | K | [store/queue.rs](../../../../crates/inser-agents/src/store/queue.rs) | [thread/queue_tray.rs](../../../../crates/inser-agents-ui/src/thread/queue_tray.rs) | [T004 à T007](tasks.md#us01) |
| [US02](spec.md#us02) | K | [store/approvals.rs](../../../../crates/inser-agents/src/store/approvals.rs) | [thread/timeline.rs](../../../../crates/inser-agents-ui/src/thread/timeline.rs) | [T008 à T011](tasks.md#us02) |
| [US03](spec.md#us03) | K | [store/sessions.rs](../../../../crates/inser-agents/src/store/sessions.rs) | [thread/context_chip.rs](../../../../crates/inser-agents-ui/src/thread/context_chip.rs) | [T012 à T015](tasks.md#us03) |
| [US04](spec.md#us04) | K+H | [store/engine.rs](../../../../crates/inser-agents/src/store/engine.rs) | [thread/model_picker.rs](../../../../crates/inser-agents-ui/src/thread/model_picker.rs) | [T016 à T020](tasks.md#us04) |
| [US05](spec.md#us05) | K+H | [store/sessions.rs](../../../../crates/inser-agents/src/store/sessions.rs) | [thread/rows_view.rs](../../../../crates/inser-agents-ui/src/thread/rows_view.rs) | [T021 à T024](tasks.md#us05) |
| [US06](spec.md#us06) | K+H | [review/copy.rs](../../../../crates/inser-agents/src/review/copy.rs) | [thread/rows_view.rs](../../../../crates/inser-agents-ui/src/thread/rows_view.rs) | [T025 à T029](tasks.md#us06) |

- **K** — contrat déjà décrit par le Kernel, à négocier et à tester.
- **H** — garantie à valider ou à ajouter côté hôte.

## Activation et retour arrière

Déployer commande par commande après essai sur moteur compatible et sur Bash sans capacité. Sans preuve d’exclusivité, bloquer seulement l’édition en place. En retour arrière, garder les brouillons, les pièces, la file et les intentions incertaines lisibles.

## Décision de livraison

Tâche 7, guidage admis, décision de plan depuis une autre fenêtre, compactage avec mesure absente. La fin de tour invalide une commande ancienne. Une erreur de réception ne déclenche aucun deuxième départ.

Les tâches T001 à T003 établissent le socle. Les tâches T030 à T032 prévoient le scénario `D31-pilotage-du-tour` et les régressions du lot. Les tests proposés restent à exécuter sur l’implémentation.
