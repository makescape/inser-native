# Plan · Du code au brouillon de revue

[Spécification](spec.md) · [Étude](research.md) · [Données](data-model.md) · [Contrats](contracts/references.md) · [Tâches](tasks.md) · [Recette](quickstart.md)

## Découpage proposé

Intégrer la sélection de code et de terminal au brouillon privé. Développer en parallèle le choix de révisions du diff. Les remarques multi-lignes peuvent d’abord utiliser le diff de session existant. Les mentions enrichies n’imposent pas de monter une forge complète.

**Premier résultat autonome** — [US07 · Joindre du code et une sortie de terminal](spec.md#us07). Deux extraits prévisualisés puis rouverts sont identiques au texte transmis. Zéro ligne hors sélection et zéro pièce dans le fil B.

## Conception

Relier les fonctionnalités par une action additive d’`inser-ui` et garder l’état dans `inser-agents`. Préserver la destination lors d’un changement de focus. Charger les révisions via le backend propriétaire, traiter les fichiers lourds hors du rendu et réutiliser un seul calcul des lignes pour les deux vues.

Les [règles communes de développement](../plan.md) s’appliquent à chaque incrément. Les chemins ci-dessous désignent les points d’intégration actuels. Les besoins supplémentaires côté hôte et plateforme figurent dans les contrats.

| US | Appui | Logique ou interface avec l’hôte | Vue ou commande | Tâches |
|---|---|---|---|---|
| [US07](spec.md#us07) | L | [actions.rs](../../../../crates/inser-ui/src/actions.rs) | [thread/attachments.rs](../../../../crates/inser-agents-ui/src/thread/attachments.rs) | [T036 à T039](tasks.md#us07) |
| [US08](spec.md#us08) | L+E | [compose/storage.rs](../../../../crates/inser-agents/src/compose/storage.rs) | [thread/mentions.rs](../../../../crates/inser-agents-ui/src/thread/mentions.rs) | [T040 à T043](tasks.md#us08) |
| [US09](spec.md#us09) | L+K | [git/mod.rs](../../../../crates/inser-core/src/git/mod.rs) | [review/code_lines.rs](../../../../crates/inser-agents-ui/src/review/code_lines.rs) | [T044 à T047](tasks.md#us09) |
| [US10](spec.md#us10) | L | [compose/drafts.rs](../../../../crates/inser-agents/src/compose/drafts.rs) | [review/diff_list/note.rs](../../../../crates/inser-agents-ui/src/review/diff_list/note.rs) | [T048 à T051](tasks.md#us10) |

- **L** — logique locale dans Inser.
- **E** — intégration à une plateforme ou à un outil tiers.
- **K** — contrat déjà décrit par le Kernel, à négocier et à tester.

## Activation et retour arrière

Introduire une lecture compatible de l’ancien format avant la première écriture. Si un client plus ancien ne sait pas lire les pièces structurées, conserver un aperçu exportable sans les perdre. Désactiver les nouvelles sources séparément, sans enlever l’accès aux brouillons.

## Décision de livraison

Une développeuse joint une sélection non enregistrée, deux notes sur des côtés différents et une erreur. Après retrait d’une pièce et relance, le brouillon est fidèle. Le diff devenu ancien exige une nouvelle cible.

Les tâches T033 à T035 établissent le socle. Les tâches T052 à T054 prévoient le scénario `D32-revue-multi-fichiers` et les régressions du lot. Les tests proposés restent à exécuter sur l’implémentation.
