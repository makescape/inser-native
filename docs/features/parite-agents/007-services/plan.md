# Plan · Continuer en arrière-plan et automatiser

[Spécification](spec.md) · [Étude](research.md) · [Données](data-model.md) · [Contrats](contracts/services.md) · [Tâches](tasks.md) · [Recette](quickstart.md)

## Découpage proposé

Préparer un hôte persistant optionnel et tester son arrêt avant d’ajouter récurrences puis événements externes. Le serveur MCP en lecture locale peut fonctionner application ouverte. Le pilotage externe nécessite aussi le guidage ciblé du lot 01.

**Premier résultat autonome** — [US39 · Laisser un tour actif après avoir quitté Inser](spec.md#us39). Deux fermetures et trois reconnexions sur un profil persistant conservent une seule exécution et une seule occurrence de chaque décision. Le profil ordinaire quitte sans laisser de service actif.

## Conception

Séparer propriétaire de profil et clients. Les occurrences sont réservées durablement avant départ. L’hôte contrôle la portée de l’opération et le reçu. Un client MCP n’accède qu’aux outils déclarés, sans transformation arbitraire de messages en appels internes. Le choix du transport de service dépend du support par plateforme et d’un essai de reprise.

Les [règles communes de développement](../plan.md) s’appliquent à chaque incrément. Les chemins ci-dessous désignent les points d’intégration actuels. Les besoins supplémentaires côté hôte et plateforme figurent dans les contrats.

| US | Appui | Logique ou interface avec l’hôte | Vue ou commande | Tâches |
|---|---|---|---|---|
| [US39](spec.md#us39) | S | [harness/daemon.rs](../../../../crates/inser-core/src/harness/daemon.rs) | [pages/harness.rs](../../../../crates/inser-agents-settings/src/pages/harness.rs) | [T199 à T203](tasks.md#us39) |
| [US40](spec.md#us40) | S | [harness/mod.rs](../../../../crates/inser-core/src/harness/mod.rs) | [pages/schedules.rs](../../../../crates/inser-agents-settings/src/pages/schedules.rs) | [T204 à T208](tasks.md#us40) |
| [US41](spec.md#us41) | S+E | [harness/mod.rs](../../../../crates/inser-core/src/harness/mod.rs) | [pages/schedules.rs](../../../../crates/inser-agents-settings/src/pages/schedules.rs) | [T209 à T213](tasks.md#us41) |
| [US42](spec.md#us42) | L+E | [harness/daemon.rs](../../../../crates/inser-core/src/harness/daemon.rs) | [pages/mcp.rs](../../../../crates/inser-agents-settings/src/pages/mcp.rs) | [T214 à T218](tasks.md#us42) |
| [US43](spec.md#us43) | L+K+E | [store/approvals.rs](../../../../crates/inser-agents/src/store/approvals.rs) | [board.rs](../../../../crates/inser-agents-shell/src/board.rs) | [T219 à T222](tasks.md#us43) |

- **S** — service ou client supplémentaire à concevoir.
- **E** — intégration à une plateforme ou à un outil tiers.
- **L** — logique locale dans Inser.
- **K** — contrat déjà décrit par le Kernel, à négocier et à tester.

## Activation et retour arrière

Toutes les fonctions sont inactives par défaut sur un profil neuf. Prévoir un retour au mode lié après réconciliation et arrêt attesté du propriétaire. Ne pas importer une règle active en silence. Suspendre les sources avant maintenance et reprendre uniquement sur décision explicite.

## Décision de livraison

Une fermeture complète et deux connexions conservent le même tour. Une règle déclenchée deux fois ne produit qu’un départ. Un client révoqué ne peut utiliser une requête en attente ni lire une page suivante.

Les tâches T196 à T198 établissent le socle. Les tâches T223 à T225 prévoient le scénario `D37-service-et-declencheurs` et les régressions du lot. Les tests proposés restent à exécuter sur l’implémentation.
