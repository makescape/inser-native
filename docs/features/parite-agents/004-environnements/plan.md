# Plan · Préparer et vérifier les environnements

[Spécification](spec.md) · [Étude](research.md) · [Données](data-model.md) · [Contrats](contracts/environnements.md) · [Tâches](tasks.md) · [Recette](quickstart.md)

## Découpage proposé

Trois parcours peuvent avancer séparément. Préparer les racines et les actions, attribuer les ports sur Mac, puis sélectionner une fenêtre. L’aperçu intégré dépend des adresses vérifiées et sa preuve enrichie du lot 02. Un appareil virtuel utilise le parcours de capture sans exiger d’aperçu web.

**Premier résultat autonome** — [US19 · Travailler sur plusieurs dépôts dans un seul fil](spec.md#us19). Deux dépôts avec le même chemin relatif produisent deux diffs distincts, deux décisions indépendantes et aucune écriture croisée. Un seul dépôt conserve son comportement actuel.

## Conception

Garder les opérations de plateforme dans `inser-core`. Réutiliser l’état de libération des terminaux avant toute suppression. Prototyper le rendu avec un processus local séparé et la restitution de trames dans GPUI. Mesurer mémoire, latence de saisie et comportement au redimensionnement sur deux copies. Vérifier la distribution du moteur et les licences avant de retenir une dépendance.

Les [règles communes de développement](../plan.md) s’appliquent à chaque incrément. Les chemins ci-dessous désignent les points d’intégration actuels. Les besoins supplémentaires côté hôte et plateforme figurent dans les contrats.

| US | Appui | Logique ou interface avec l’hôte | Vue ou commande | Tâches |
|---|---|---|---|---|
| [US19](spec.md#us19) | K+H | [new_session.rs](../../../../crates/inser-agents/src/new_session.rs) | [quick_start.rs](../../../../crates/inser-agents-shell/src/quick_start.rs) | [T096 à T100](tasks.md#us19) |
| [US20](spec.md#us20) | L+E | [review/terminals.rs](../../../../crates/inser-agents/src/review/terminals.rs) | [review/task_terminal.rs](../../../../crates/inser-agents-ui/src/review/task_terminal.rs) | [T101 à T104](tasks.md#us20) |
| [US21](spec.md#us21) | K+H | [review/actions.rs](../../../../crates/inser-agents/src/review/actions.rs) | [session_menu.rs](../../../../crates/inser-agents-shell/src/session_menu.rs) | [T105 à T108](tasks.md#us21) |
| [US22](spec.md#us22) | L+E | [session_panel.rs](../../../../crates/inser-core/src/session_panel.rs) | [session_panel.rs](../../../../crates/inser-agents-shell/src/session_panel.rs) | [T109 à T112](tasks.md#us22) |
| [US23](spec.md#us23) | E | [backend/mod.rs](../../../../crates/inser-core/src/backend/mod.rs) | [review/new_tab.rs](../../../../crates/inser-agents-ui/src/review/new_tab.rs) | [T113 à T117](tasks.md#us23) |
| [US24](spec.md#us24) | E | [review/tabs.rs](../../../../crates/inser-agents/src/review/tabs.rs) | [thread/attachments.rs](../../../../crates/inser-agents-ui/src/thread/attachments.rs) | [T118 à T121](tasks.md#us24) |
| [US25](spec.md#us25) | L+E | [backend/mod.rs](../../../../crates/inser-core/src/backend/mod.rs) | [thread/images.rs](../../../../crates/inser-agents-ui/src/thread/images.rs) | [T122 à T125](tasks.md#us25) |
| [US26](spec.md#us26) | E | [backend/mod.rs](../../../../crates/inser-core/src/backend/mod.rs) | [review/new_tab.rs](../../../../crates/inser-agents-ui/src/review/new_tab.rs) | [T126 à T130](tasks.md#us26) |

- **K** — contrat déjà décrit par le Kernel, à négocier et à tester.
- **H** — garantie à valider ou à ajouter côté hôte.
- **L** — logique locale dans Inser.
- **E** — intégration à une plateforme ou à un outil tiers.

## Activation et retour arrière

Activer chaque capacité par machine. Sans rendu compatible, le lien externe reste proposé. Fermer une vue ne tue aucun service tiers. En cas d’arrêt, libérer les ressources possédées avec confirmation sur les données et préserver tout état d’origine incertain.

## Décision de livraison

Deux variantes tournent simultanément. Chacune atteint sa page et produit une capture qualifiée. Une modification ajoutée avant le nettoyage bloque la suppression de sa copie. La fenêtre et l’appareil virtuel requièrent aussi leur recette propre.

Les tâches T093 à T095 établissent le socle. Les tâches T131 à T133 prévoient le scénario `D34-deux-environnements` et les régressions du lot. Les tests proposés restent à exécuter sur l’implémentation.
