# Plan · Terminer une revue GitHub

[Spécification](spec.md) · [Étude](research.md) · [Données](data-model.md) · [Contrats](contracts/github.md) · [Tâches](tasks.md) · [Recette](quickstart.md)

## Découpage proposé

Livrer le rattachement et la lecture avant tout effet distant. Développer la CI et les discussions sur la même identité de PR, puis la préparation de correction. Ajouter successivement création de brouillon, avis, squash et dépendances de pile.

**Premier résultat autonome** — [US11 · Lier la bonne PR à la session](spec.md#us11). Sur deux dépôts homonymes, un fork et deux branches locales, les quatre ouvertures retrouvent la PR attendue. Aucune écriture distante n’est émise.

## Conception

Préserver `session_pull_request` comme suggestion de compatibilité. Isoler les lectures et commandes GitHub dans le backend avec des réponses typées et des délais bornés. Réutiliser les comptes et mécanismes de l’environnement GitHub disponibles. Ne déduire aucun droit d’écriture du simple succès d’une lecture. Utiliser une forge factice pour compter les effets.

Les [règles communes de développement](../plan.md) s’appliquent à chaque incrément. Les chemins ci-dessous désignent les points d’intégration actuels. Les besoins supplémentaires côté hôte et plateforme figurent dans les contrats.

| US | Appui | Logique ou interface avec l’hôte | Vue ou commande | Tâches |
|---|---|---|---|---|
| [US11](spec.md#us11) | L+E | [session_panel.rs](../../../../crates/inser-core/src/session_panel.rs) | [session_panel.rs](../../../../crates/inser-agents-shell/src/session_panel.rs) | [T058 à T061](tasks.md#us11) |
| [US12](spec.md#us12) | E | [session_panel.rs](../../../../crates/inser-core/src/session_panel.rs) | [session_panel.rs](../../../../crates/inser-agents-shell/src/session_panel.rs) | [T062 à T065](tasks.md#us12) |
| [US13](spec.md#us13) | E | [review/links.rs](../../../../crates/inser-agents/src/review/links.rs) | [session_panel.rs](../../../../crates/inser-agents-shell/src/session_panel.rs) | [T066 à T069](tasks.md#us13) |
| [US14](spec.md#us14) | L+E | [review/actions.rs](../../../../crates/inser-agents/src/review/actions.rs) | [session_panel.rs](../../../../crates/inser-agents-shell/src/session_panel.rs) | [T070 à T073](tasks.md#us14) |
| [US15](spec.md#us15) | K+E | [review/copy.rs](../../../../crates/inser-agents/src/review/copy.rs) | [session_panel.rs](../../../../crates/inser-agents-shell/src/session_panel.rs) | [T074 à T077](tasks.md#us15) |
| [US16](spec.md#us16) | E | [review/actions.rs](../../../../crates/inser-agents/src/review/actions.rs) | [session_panel.rs](../../../../crates/inser-agents-shell/src/session_panel.rs) | [T078 à T081](tasks.md#us16) |
| [US17](spec.md#us17) | E | [review/actions.rs](../../../../crates/inser-agents/src/review/actions.rs) | [session_panel.rs](../../../../crates/inser-agents-shell/src/session_panel.rs) | [T082 à T085](tasks.md#us17) |
| [US18](spec.md#us18) | E | [session_panel.rs](../../../../crates/inser-core/src/session_panel.rs) | [session_panel.rs](../../../../crates/inser-agents-shell/src/session_panel.rs) | [T086 à T089](tasks.md#us18) |

- **L** — logique locale dans Inser.
- **E** — intégration à une plateforme ou à un outil tiers.
- **K** — contrat déjà décrit par le Kernel, à négocier et à tester.

## Activation et retour arrière

Couper indépendamment suivi, publication, avis et fusion en cas de problème. La lecture datée et l’accès au lien distant restent possibles quand les droits le permettent. Les reçus d’un effet réel sont conservés sans tentative de compensation automatique.

## Décision de livraison

La copie A publie une autre PR que le projet principal. Un échec revient dans le fil de A, la tête change pendant la correction, puis une revue confirme le bon commit. Contrôler séparément refus de squash et passage en file.

Les tâches T055 à T057 établissent le socle. Les tâches T090 à T092 prévoient le scénario `D33-revue-github` et les régressions du lot. Les tests proposés restent à exécuter sur l’implémentation.
