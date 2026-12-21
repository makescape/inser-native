# Étude · Continuer ailleurs et partager un résultat

[Spécification et références par US](spec.md) · [Plan du lot](plan.md) · [Comparatif du 15 décembre 2026](../../../reviews/2026-12-15-comparatif-agents.md)

## Observations

L’[accès SSH](../../../../crates/inser-core/src/remote.rs#L1-L7) rattache des dossiers au workspace. Le module [relay](../../../../crates/inser-core/src/harness/relay.rs#L1-L4) traite les quotas. Aucun de ces parcours ne fournit un client distant de tâches. La [fiche de session](../../../../crates/inser-agents-shell/src/session_panel/dashboard.rs) expose des résultats et images dont l’utilisateur peut extraire une version à conserver.

## Arbitrages et hypothèses

- **US44 et US45** — [T3 Code](https://t3.codes/docs/remote-access) distingue appareils et accès Web. [Synara](https://www.trysynara.com/docs/features/remote-connections) présente Alto et ses clients iPhone et iPad en bêta. [Paradev](https://docs.paradev.com/mobile) documente iOS, iPadOS et Android. Une application installable et un client Web sont deux livrables explicites. Le premier incrément distant porte sur la lecture, puis les actions conditionnelles. Le mobile n’implique pas l’accès au terminal de la machine.
- **US46 et US47** — Une [bibliothèque de projet](https://www.trysynara.com/docs/features/hubs), les [visuels de Synara](https://www.trysynara.com/docs/features/inline-visuals), les [MCP Apps de T3 Code](https://t3.codes/docs/html-renders) et les [pages Paradev](https://docs.paradev.com/pages) ne couvrent pas la même chose. Proposer des versions immuables et un sous-ensemble déclaratif rendu en GPUI. Le support général de code actif ou d’applications HTML n’est pas inclus.
- **US48** — Les [liens invités de T3 Code](https://t3.codes/docs/guest-links) restent en Labs. Les [commentaires sur les pages Paradev](https://docs.paradev.com/pages) justifient un rôle distinct du lecteur. Un partage Inser vise une version choisie. Le propriétaire visualise ce que recevra l’invité avant de copier le lien.

## Vérification qui conditionne la livraison

La pile technique des clients compagnons reste à choisir sur preuve de faisabilité, sans ajouter de dépendance au client natif. Exiger une recette sur les plateformes annoncées et deux sessions réseau indépendantes pour la révocation. L’application hôte ne peut garantir l’effacement d’une copie déjà exportée.
