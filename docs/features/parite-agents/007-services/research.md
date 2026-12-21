# Étude · Continuer en arrière-plan et automatiser

[Spécification et références par US](spec.md) · [Plan du lot](plan.md) · [Comparatif du 15 décembre 2026](../../../reviews/2026-12-15-comparatif-agents.md)

## Observations

La [fermeture de l’application](../../../../crates/inser-core/src/harness/mod.rs#L909-L923) arrête le daemon. [L’écran historique](../../../../crates/inser-agents-settings/src/pages/schedules.rs#L1-L9) suppose une planification dont les méthodes ont été retirées (archive Orcharness `v0.6.1:rpc/src/lib.rs#L44-L60`). Le [filtrage des pages](../../../../crates/inser-agents/src/store/mod.rs#L789-L812) doit continuer à fonctionner. La présence d’un [client MCP](../../../../crates/inser-agents/src/harness/client.rs#L552-L574) n’établit aucun contrat de serveur Inser.

## Arbitrages et hypothèses

- **US39** — [T3 Code](https://t3.codes/docs/background-service) propose un service et [Synara](https://www.trysynara.com/docs/workflows/headless-server) un hôte sans interface. [Paradev](https://docs.paradev.com/keep-agents-running) distingue continuité des agents et disponibilité de l’hôte. Choisir explicitement le propriétaire du profil avant la session. Une fenêtre détachée ne suffit pas pour garantir la survie à la fermeture du processus.
- **US40 et US41** — Unir le cycle de vie des règles horaires et événementielles, avec identités de livraison distinctes. Les [workflows T3 Code](https://t3.codes/docs/workflows) sont en Labs, les [automatisations Synara](https://www.trysynara.com/docs/workflows/automations) prévoient des conditions d’arrêt et les [sources de Paradev](https://docs.paradev.com/automations) dépendent de l’offre. Les choix pour les heures saisonnières et la pause après trois échecs sont des hypothèses Inser. Vérifier la déduplication sur les [recommandations de livraison de GitHub](https://docs.github.com/en/webhooks/using-webhooks/best-practices-for-using-webhooks).
- **US42 et US43** — Comparer [T3 Code](https://t3.codes/docs/outside-agents), [Synara](https://www.trysynara.com/docs/workflows/external-mcp) et [Paradev](https://docs.paradev.com/mcp-server). Proposer d’abord une consultation locale des projets choisis, puis des [outils MCP](https://modelcontextprotocol.io/specification/latest/server/tools) à portée étroite. Aucune exposition directe de l’ensemble des méthodes du daemon.

## Vérification qui conditionne la livraison

Exiger une reprise par lecture sur une panne entre enregistrement et effet. L’absence de mécanisme de preuve bloque le rejeu automatique. Aucune règle n’est activée par migration. La lecture MCP locale peut être livrée avec l’application ouverte sans dépendre de l’hébergement persistant.
