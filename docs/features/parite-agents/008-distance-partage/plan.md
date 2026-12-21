# Plan · Continuer ailleurs et partager un résultat

[Spécification](spec.md) · [Étude](research.md) · [Données](data-model.md) · [Contrats](contracts/partage.md) · [Tâches](tasks.md) · [Recette](quickstart.md)

## Découpage proposé

Commencer par l’association en consultation, puis le client Web et la décision sur mobile. La bibliothèque locale peut démarrer indépendamment. Les documents interactifs reposent sur ses versions. Le partage distant nécessite une autorité de droits et une version volontairement rendue accessible.

**Premier résultat autonome** — [US44 · Rattacher un hôte Agents distant](spec.md#us44). Depuis deux clients et deux hôtes homonymes, chaque message atteint seulement la session choisie. Une reconnexion n’ajoute aucun tour et un appareil révoqué ne reçoit plus de données.

## Conception

Construire le contrat partagé avant de choisir la pile des compagnons. Garder les applications iOS, iPadOS, Android et le client Web distincts du binaire GPUI. Définir les projets clients dans leurs espaces de développement dédiés une fois la plateforme retenue. Ne pas charger de script fourni par un document utilisateur. Isoler le lecteur invité des commandes de session.

Les [règles communes de développement](../plan.md) s’appliquent à chaque incrément. Les chemins ci-dessous désignent les points d’intégration actuels. Les besoins supplémentaires côté hôte et plateforme figurent dans les contrats.

| US | Appui | Logique ou interface avec l’hôte | Vue ou commande | Tâches |
|---|---|---|---|---|
| [US44](spec.md#us44) | S | [harness/mod.rs](../../../../crates/inser-core/src/harness/mod.rs) | [pages/harness.rs](../../../../crates/inser-agents-settings/src/pages/harness.rs) | [T229 à T233](tasks.md#us44) |
| [US45](spec.md#us45) | S+E | [harness/mod.rs](../../../../crates/inser-core/src/harness/mod.rs) | [pages/harness.rs](../../../../crates/inser-agents-settings/src/pages/harness.rs) | [T234 à T239](tasks.md#us45) |
| [US46](spec.md#us46) | L+S | [store/mod.rs](../../../../crates/inser-core/src/store/mod.rs) | [session_panel/dashboard.rs](../../../../crates/inser-agents-shell/src/session_panel/dashboard.rs) | [T240 à T244](tasks.md#us46) |
| [US47](spec.md#us47) | L | [review/tabs.rs](../../../../crates/inser-agents/src/review/tabs.rs) | [review/files_tab.rs](../../../../crates/inser-agents-ui/src/review/files_tab.rs) | [T245 à T248](tasks.md#us47) |
| [US48](spec.md#us48) | S | [harness/mod.rs](../../../../crates/inser-core/src/harness/mod.rs) | [session_panel/dashboard.rs](../../../../crates/inser-agents-shell/src/session_panel/dashboard.rs) | [T249 à T253](tasks.md#us48) |

- **S** — service ou client supplémentaire à concevoir.
- **E** — intégration à une plateforme ou à un outil tiers.
- **L** — logique locale dans Inser.

## Activation et retour arrière

Activer par projet et appareil. Déployer d’abord en lecture, vérifier révocation et reprise hors ligne puis ouvrir les actions. Une coupure du partage laisse la bibliothèque locale fonctionnelle. Une nouvelle version reste privée jusqu’à une nouvelle décision de partage.

## Décision de livraison

Un appareil distant revient sur une demande déjà résolue. Un invité limité à la version 2 reste exclu de la version 3 et perd la lecture dès révocation. Les fichiers exportés précédemment restent hors de portée de cette révocation.

Les tâches T226 à T228 établissent le socle. Les tâches T254 à T256 prévoient le scénario `D38-appareils-et-partage` et les régressions du lot. Les tests proposés restent à exécuter sur l’implémentation.

## Frontières d’exécution du rattachement

L’hôte conserve le dossier, les processus, le journal et l’autorité sur les décisions. Le poste associé et le client Web ont chacun leurs propres droits. Ils relisent les événements et les reçus par hôte sans basculer vers le profil local. Une révocation efface les données reçues à la prochaine communication. Elle ne permet pas de rappeler des copies déjà exportées ni d’effacer un appareil déconnecté.

Le [banc et le contrat du rattachement](../../../rattachement-agents.md) précisent les limites. Ni le service local ni un accès dossier SSH ne fournissent le transport authentifié, les reçus persistants ou le service Web requis.
