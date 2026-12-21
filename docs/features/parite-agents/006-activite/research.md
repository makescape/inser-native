# Étude · Retrouver son travail et connecter ses outils

[Spécification et références par US](spec.md) · [Plan du lot](plan.md) · [Comparatif du 15 décembre 2026](../../../reviews/2026-12-15-comparatif-agents.md)

## Observations

La [migration](../../../../crates/inser-migrate/src/lib.rs#L1-L17) reprend des préférences. La [liste des sessions](../../../../crates/inser-agents/src/harness/client.rs#L357-L361) reflète le profil du daemon. Le [Board](../../../../crates/inser-agents-shell/src/board.rs#L210-L248) projette les sessions. Les [réglages MCP](../../../../crates/inser-agents/src/harness/client.rs#L552-L574) offrent déjà ajout, activation et test. Les types de l’hôte (archive Orcharness `v0.6.1:rpc/src/mcp.rs`) prévoient aussi des statuts par tâche, la connexion et les prompts.

## Arbitrages et hypothèses

- **US34** — [T3 Code](https://t3.codes/docs/welcome-page) présente l’import à l’accueil. [Synara](https://www.trysynara.com/docs/features/project-import) permet de sélectionner un projet ou une conversation et de retrouver son dossier. [Paradev](https://docs.paradev.com/migrate-from-t3-code) documente la reprise de worktrees. Importer une archive est utile même lorsque le fournisseur ne garantit aucune reprise native. La provenance du dossier empêche un nettoyage automatique abusif.
- **US35 et US36** — Relier les [tickets de T3 Code](https://t3.codes/docs/source-control), [l’Inbox de Synara](https://www.trysynara.com/docs/features/tasks-and-inbox) et les [notifications de Paradev](https://docs.paradev.com/agent-status) à une projection commune du Board. Le numéro unique d’une issue ne suffit pas entre organisations. Garder la première intégration des tickets en lecture seule.
- **US37 et US38** — S’appuyer sur la [portée projet de T3 Code](https://t3.codes/docs/tools) et le [catalogue Synara](https://www.trysynara.com/docs/features/connectors). Les [plugins Paradev](https://docs.paradev.com/plugins/overview) illustrent la découverte d’outils. Un plugin ou une compétence ne prouve aucune compatibilité avec un prompt MCP. Suivre la [distinction du protocole MCP](https://modelcontextprotocol.io/specification/latest/server/prompts) entre découverte, paramètres et résultat.

## Vérification qui conditionne la livraison

Vérifier sur des corpus fictifs versionnés que les deux importeurs tolèrent une dernière entrée partielle. Confirmer l’authentification puis la lecture d’un prompt avec un serveur de recette, y compris après révocation. L’exposition d’Inser en tant que serveur reste indépendante du client et relève du [lot 07](../007-services/spec.md#us42).
