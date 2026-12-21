# Étude · Piloter un tour et reprendre le fil

[Spécification et références par US](spec.md) · [Plan du lot](plan.md) · [Comparatif du 15 décembre 2026](../../../reviews/2026-12-15-comparatif-agents.md)

## Observations

La [file de messages](../../../../crates/inser-agents/src/store/queue.rs#L1026-L1056) conserve les demandes et la [commande immédiate](../../../../crates/inser-agents-ui/src/thread/queue_tray.rs#L103) interrompt le travail. La [jauge](../../../../crates/inser-agents/src/thread/context_usage.rs) distingue plusieurs origines de mesure. Le [choix du moteur](../../../../crates/inser-agents/src/store/engine.rs#L1-L21) concerne l’envoi futur, y compris les messages en attente. Le [relais après quota](../../../../crates/inser-agents/src/store/relay.rs) demande déjà un accord. Les [actions de revue](../../../../crates/inser-agents/src/review/copy.rs#L15-L29) traitent les fichiers.

Le contrat des sessions (archive Orcharness `v0.6.1:rpc/src/session.rs#L130-L231`) distingue guidage et proposition de plan. La validation de l’hôte (archive Orcharness `v0.6.1:kernel/host/src/rpc.rs#L727-L773`) fixe les limites de texte. Le compactage (archive Orcharness `v0.6.1:kernel/host/src/sessions.rs#L1185-L1201`) suppose une session ouverte au repos. Les types d’édition du tour (archive Orcharness `v0.6.1:rpc/src/session.rs#L915-L935`) ne fournissent aucune précondition de version à l’appelant.

## Arbitrages et hypothèses

- **US01 à US03** — Garder les trois intentions visibles. [Paradev](https://docs.paradev.com/chat) documente plusieurs comportements de repli. Dans Inser, l’action d’interrompre reste volontaire. [Synara](https://www.trysynara.com/docs/providers) justifie une découverte par moteur. L’accord porte sur la proposition affichée. La réduction du contexte reste une action séparée, comme la [commande de T3 Code](https://t3.codes/docs/composer).
- **US04** — [T3 Code](https://t3.codes/docs/portable-handoffs) borne le transfert, [Synara](https://www.trysynara.com/docs/workflows/handoffs) conserve le worktree et [Paradev](https://docs.paradev.com/agent-sessions) documente une session de destination. Montrer les éléments attestés et permettre la copie choisie vers un autre fil. Éviter la promesse d’un état fournisseur intégral.
- **US05 et US06** — La distinction de [T3 Code entre les deux retours](https://t3.codes/docs/composer) et les [variantes de Synara](https://www.trysynara.com/docs/workflows/forks) motivent deux gestes. Une édition du sommet est limitée par le contrat. Une reprise antérieure reste une variante isolée. Les effets externes déjà produits ne sont jamais annulés par la conversation.

## Vérification qui conditionne la livraison

Vérifier sur chaque moteur le résultat réel d’une réduction, l’effet d’une édition sur les fichiers et l’historique disponible après une bifurcation. Sans preuve, maintenir l’action concernée indisponible avec copie du texte possible. La proposition de gestion d’une concurrence multi-client est détaillée dans le contrat.
