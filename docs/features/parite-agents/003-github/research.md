# Étude · Terminer une revue GitHub

[Spécification et références par US](spec.md) · [Plan du lot](plan.md) · [Comparatif du 15 décembre 2026](../../../reviews/2026-12-15-comparatif-agents.md)

## Observations

La [fiche système](../../../../crates/inser-core/src/session_panel.rs#L262-L316) lit numéro, titre, URL, état et statut de brouillon sur la branche locale. Le [lien publié](../../../../crates/inser-agents-shell/src/session_panel.rs#L1008-L1055) peut désigner une autre branche. Les [actions existantes](../../../../crates/inser-agents/src/review/actions.rs#L1-L9) revalident déjà une confirmation et relisent l’état après une réponse perdue. Le [contrat client](../../../../crates/inser-agents/src/harness/contract.rs) distingue `PublishedPullRequest`, `Draft`, `Compare` et `pull_request_error`. Les options de publication et de rebase sont désactivées sur le profil de référence.

## Arbitrages et hypothèses

- **US11 à US14** — Les [PR suivies de T3 Code](https://t3.codes/docs/source-control), [l’espace GitHub de Synara](https://www.trysynara.com/docs/workflows/pull-requests) et le [retour vers l’agent de Paradev](https://docs.paradev.com/pull-requests) justifient un parcours de lecture complet avant toute écriture. Une correction commence dans un brouillon privé. L’autocorrection sans interaction relève des règles du [lot 07](../007-services/spec.md#us41), avec approbations inchangées.
- **US15 et US16** — Un reçu de push, un brouillon de PR et un avis public ont des effets différents. En suivre les identités séparément. Préférer le rattachement à une PR existante après coupure à une nouvelle tentative de publication.
- **US17 et US18** — Les trois guides documentent les piles. Le dépôt impose le squash par défaut. Une file imposée par GitHub reste souveraine. Une pile déduite des noms de branches n’autorise pas une mise à jour en masse. Les réécritures d’historique sont hors programme.

## Limites des interfaces externes

La [lecture des contrôles](https://docs.github.com/en/rest/checks/runs) doit conserver la révision réellement testée. Les [avis de revue](https://docs.github.com/en/rest/pulls/reviews) et les [commentaires de diff](https://docs.github.com/en/rest/pulls/comments) ont des objets distincts. La [fusion GitHub](https://docs.github.com/en/rest/pulls/pulls) permet de contraindre la tête et la stratégie. Cette condition ne fige pas la branche de base. Si les garanties exigées par la politique du dépôt dépassent celles disponibles, arrêter à la revue. L’adaptation aux autres forges reste hors de la première version.
