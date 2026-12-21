# Contrats · Déléguer et comparer des solutions

[Étude et références](../research.md) · [Données](../data-model.md) · [Règles communes](../../plan.md)

Les obligations décrites ici sont proposées pour Inser. Les appels existants sont identifiés par leur nom. Les autres opérations restent à concevoir.

- **K** — contrat déjà décrit par le Kernel, à négocier et à tester.
- **H** — garantie à valider ou à ajouter côté hôte.
- **L** — logique locale dans Inser.

<a id="us27"></a>

## [US27](../spec.md#us27) · Enfant de tour · K

Exiger `agentInterruptProtocol=1` et `harness_interrupt_agent`. Envoyer `taskId`, `expectedTurn` et `agentId` issus du même événement. Ne cibler ni le libellé de l’enfant ni une session autonome par cette méthode.

**Résultat et reprise** — `interrupted` confirme l’arrêt. `not_running` impose de relire la liste. `unsupported` retire la commande pour cette capacité. Sur réponse inconnue, attendre le journal du parent. Ne jamais substituer `harness_interrupt`, `harness_stop` ou la fermeture du fil.

[Tests de contrat](../quickstart.md#us27)

<a id="us28"></a>

## [US28](../spec.md#us28) · Plan et travailleur · K+H

Découvrir séparément `workersProtocol=1` et `harness_workers`, `planControlProtocol=1` et `harness_plan_state` ou `harness_plan_control`. Les commandes de plan prennent `taskId` et `action` valant `pause`, `resume` ou `stop`. Pour un nouveau départ de travailleurs respecter moteur, worktree et mode éligibles.

**Résultat et reprise** — `pause` suspend les admissions. Sur le Kernel de référence, `stop` peut interrompre le tour du coordinateur et ses travailleurs. Montrer cette portée avant accord puis relire chaque exécution. La reprise rend les départs possibles sans promettre une avance automatique. Les données de dépendance et de tentative absentes doivent être complétées côté hôte avant la recette complète. Une liste vide ne prouve pas la possibilité de créer.

[Tests de contrat](../quickstart.md#us28)

<a id="us29"></a>

## [US29](../spec.md#us29) · Objectif et vérification · K+H

Sur profil compatible avec `runtime.goal`, vérifier séparément `harness_goal_set`, `harness_goal_get` et `harness_goal_control`. Le contrat de définition prévoit `objective`, `checks` et `limits` avec `continuations`, `seconds` et `tokens`. Présenter les commandes de contrôle avant autorisation. Ne pas doubler une définition par l’envoi de `/goal`.

**Résultat et reprise** — Relire le démarrage effectif et l’état avec l’hôte. `pause`, `resume` et `clear` ont des effets différents. Sans résultat lié à la bonne révision, afficher « À vérifier ». Un tarif ou une limite globale inconnus interdisent de promettre une garantie monétaire. Aucun appel à l’ancien budget partagé.

[Tests de contrat](../quickstart.md#us29)

<a id="us30"></a>

## [US30](../spec.md#us30) · Groupe et tentative · L+H

Écrire le groupe avant tout lancement. Chaque essai doit prouver sa base et son isolation avant le premier tour. Le `StartCall` actuel ne porte pas de révision Git imposée. Employer des copies préalablement créées et vérifiées si le contrat le garantit, sinon demander à l’hôte une création conditionnelle sur révision.

**Résultat et reprise** — Deux à quatre est une proposition alignée sur les quatre volets, sous réserve des capacités et des places. Un échec est local à la variante. Sur délai, retrouver la tâche par son identité avant toute nouvelle tentative. Toute divergence de base rend la comparaison non admissible et empêche un départ présenté comme identique.

[Tests de contrat](../quickstart.md#us30)

<a id="us31"></a>

## [US31](../spec.md#us31) · Preuve de comparaison · L

Lire les diffs et les mesures de chaque tâche et joindre les preuves par tentative. Vérifier base, révision, commande et environnement avant de permettre une comparaison directe. Un lancement commun de tests requiert l’autorisation des actions de projet, une preuve existante suffit pour l’affichage.

**Résultat et reprise** — Marquer un contrôle ancien si les fichiers ont évolué. Ne pas additionner des devises distinctes ou confondre temps écoulé et durée cumulée des agents. Afficher les résultats partiels et le nombre d’essais sans mesure. Aucun gagnant automatique.

[Tests de contrat](../quickstart.md#us31)

<a id="us32"></a>

## [US32](../spec.md#us32) · Choix et application · L+K

Réutiliser la confirmation et le chemin `harness_apply_changes` pour la tâche choisie seulement après relecture de son dernier état, du projet et de la capacité d’application. Refuser une tentative active, une base différente ou un projet devenu incompatible.

**Résultat et reprise** — Une sélection n’est pas une application. Sur réponse perdue, rapprocher changements et état de récupération existant. Ne pas lancer un second patch, un push ou une libération implicite. Si l’hôte ne garantit pas la cible relue, bloquer et proposer l’ouverture du diff.

[Tests de contrat](../quickstart.md#us32)

<a id="us33"></a>

## [US33](../spec.md#us33) · Proposition d’assemblage · H

Contrat hôte à concevoir. Demander une proposition liée aux contributions, une matérialisation isolée idempotente et une lecture du résultat par identifiant. Exiger une preuve de contrôle sur la copie assemblée avant admission des dépendants et une réservation atomique des plafonds annoncés.

**Résultat et reprise** — Ne jamais appeler `harness_plan_assembly` ni `harness_budget_pool` sur le Kernel de référence. Bloquer les dépendants sur conflit, absence de preuve ou plafond non garanti. Une réponse perdue appelle une lecture, jamais une seconde matérialisation. Les contributions d’origine restent accessibles.

[Tests de contrat](../quickstart.md#us33)
