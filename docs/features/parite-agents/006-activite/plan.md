# Plan · Retrouver son travail et connecter ses outils

[Spécification](spec.md) · [Étude](research.md) · [Données](data-model.md) · [Contrats](contracts/activite.md) · [Tâches](tasks.md) · [Recette](quickstart.md)

## Découpage proposé

Livrer import, tâches et connecteurs indépendamment. Le filtre du Board réutilise les tâches et les événements de session. Le catalogue peut être utilisable avant la disponibilité de l’autorisation interactive.

**Premier résultat autonome** — [US34 · Importer un historique Codex ou Claude](spec.md#us34). Pour trois conversations valides et une entrée corrompue, deux imports donnent trois fils uniques et une erreur traçable, zéro tour démarré et des sources inchangées.

## Conception

Distinguer historique importé et conversation mutable. Indexer les tickets par origine externe et projet. Recalculer les éléments à traiter à partir du même état pour la palette et les fenêtres. La connexion MCP appartient au couple hôte et serveur, le statut reste spécifique à la tâche. Aucune conservation locale de jetons dans les réglages.

Les [règles communes de développement](../plan.md) s’appliquent à chaque incrément. Les chemins ci-dessous désignent les points d’intégration actuels. Les besoins supplémentaires côté hôte et plateforme figurent dans les contrats.

| US | Appui | Logique ou interface avec l’hôte | Vue ou commande | Tâches |
|---|---|---|---|---|
| [US34](spec.md#us34) | L+H | [persist.rs](../../../../crates/inser-agents/src/persist.rs) | [quick_start.rs](../../../../crates/inser-agents-shell/src/quick_start.rs) | [T173 à T176](tasks.md#us34) |
| [US35](spec.md#us35) | L+E | [store/sessions.rs](../../../../crates/inser-agents/src/store/sessions.rs) | [board.rs](../../../../crates/inser-agents-shell/src/board.rs) | [T177 à T180](tasks.md#us35) |
| [US36](spec.md#us36) | L+E | [derive.rs](../../../../crates/inser-agents/src/derive.rs) | [board.rs](../../../../crates/inser-agents-shell/src/board.rs) | [T181 à T184](tasks.md#us36) |
| [US37](spec.md#us37) | L+K | [settings/mcp.rs](../../../../crates/inser-agents/src/settings/mcp.rs) | [pages/mcp.rs](../../../../crates/inser-agents-settings/src/pages/mcp.rs) | [T185 à T188](tasks.md#us37) |
| [US38](spec.md#us38) | K | [harness/client.rs](../../../../crates/inser-agents/src/harness/client.rs) | [pages/mcp.rs](../../../../crates/inser-agents-settings/src/pages/mcp.rs) | [T189 à T192](tasks.md#us38) |

- **L** — logique locale dans Inser.
- **H** — garantie à valider ou à ajouter côté hôte.
- **E** — intégration à une plateforme ou à un outil tiers.
- **K** — contrat déjà décrit par le Kernel, à négocier et à tester.

## Activation et retour arrière

Commencer par l’aperçu d’import sans écriture sur les sources. Introduire les nouveaux index à côté des préférences existantes. Si la connexion automatique ou le catalogue est coupé, l’ajout manuel et les serveurs déjà configurés restent disponibles. Les tâches restent exportables localement.

## Décision de livraison

Une conversation relocalisée est retrouvée après deux imports. Une tâche devient une seule session, une alerte résolue ne réapparaît pas et le second projet ne reçoit pas les outils privés du premier.

Les tâches T170 à T172 établissent le socle. Les tâches T193 à T195 prévoient le scénario `D36-import-et-taches` et les régressions du lot. Les tests proposés restent à exécuter sur l’implémentation.
