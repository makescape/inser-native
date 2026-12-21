# Étude · Déléguer et comparer des solutions

[Spécification et références par US](spec.md) · [Plan du lot](plan.md) · [Comparatif du 15 décembre 2026](../../../reviews/2026-12-15-comparatif-agents.md)

## Observations

L’[onglet Agents](../../../../crates/inser-agents-ui/src/review/agents_tab.rs), le [suivi des missions](../../../../crates/inser-agents/src/review/missions.rs) et les [objectifs](../../../../crates/inser-agents/src/thread/goals.rs#L1-L8) existent déjà. [Les conditions de départ](../../../../crates/inser-agents/src/store/mod.rs#L810-L853) distinguent moteur, mode, worktree et capacité de lecture. Le [nombre de volets](../../../../crates/inser-agents/src/store/types.rs#L47) motive une première limite de quatre variantes.

La description des travailleurs (archive Orcharness `v0.6.1:docs/agents/workers.md`) et les types de contrôle (archive Orcharness `v0.6.1:rpc/src/session.rs#L846-L881`) excluent toute promesse d’avance automatique depuis le simple état de la mission. Le registre RPC (archive Orcharness `v0.6.1:rpc/src/lib.rs#L44-L60`) documente les retraits.

## Arbitrages et hypothèses

- **US27 à US29** — Les [délégations de T3 Code](https://t3.codes/docs/subagents), les [actions sur enfant de Synara](https://www.trysynara.com/docs/features/subagents) et la [coordination de Paradev](https://docs.paradev.com/orchestration) décrivent des unités différentes. Distinguer une interruption d’enfant, l’arrêt de nouveaux départs et le contrôle d’un objectif. Les limites d’objectif du Kernel (archive Orcharness `v0.6.1:rpc/src/session.rs#L782-L821`) portent sur des unités de travail. Ne pas en déduire un plafond financier mutualisé.
- **US30 à US32** — [T3 Code](https://t3.codes/docs/thread-sidebar) documente l’envoi à plusieurs modèles. [Synara](https://www.trysynara.com/docs/workflows/parallel-agents) insiste sur l’isolation des rédacteurs. [Paradev](https://docs.paradev.com/recipes/race-agents) propose la répétition de la même consigne ou la CLI. Les colonnes de preuves et l’application confirmée constituent notre choix. Le démarrage de groupe peut fonctionner sans coordinateur natif dès lors que la base est garantie.
- **US33** — Une [coordination avec intégrateur](https://www.trysynara.com/docs/workflows/agent-gateway) motive la distinction entre solutions concurrentes et contributions complémentaires. L’assemblage doit produire une copie vérifiée. Le prix d’un modèle inconnu ou une tentative non confirmée interdit de déclarer une limite globale respectée.

## Spécifications antérieures

Garder les scénarios compatibles des [objectifs et sous-agents](../../objectifs-sous-agents/spec.md) et de l’[orchestration vérifiée](../../orchestration-missions/spec.md). [DEV-INS-8](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-8) porte l’inspecteur complet des missions. US28 couvre les profils dissociant travailleurs, plan et missions. La mise en œuvre de l’arrêt (archive Orcharness `v0.6.1:kernel/host/src/sessions.rs#L370-L398`) peut interrompre le coordinateur et ses travailleurs, au-delà du commentaire du type RPC. US33 ne réactive pas les méthodes signalées dans [DEV-INS-7](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-7). Si un nouveau protocole apparaît, le vérifier sur paquet cible avant de lever la restriction d’US33.
