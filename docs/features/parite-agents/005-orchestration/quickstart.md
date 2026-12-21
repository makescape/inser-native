# Recette · Déléguer et comparer des solutions

[Spécification](spec.md) · [Plan](plan.md) · [Tâches](tasks.md) · [Contrats](contracts/orchestration.md)

## Préparer un essai isolé

Trois copies de la même révision, un moteur déterministe par variante, un prix volontairement absent, deux délégations homonymes et un coordinateur dont les capacités sont configurables.

Restaurer le jeu de départ avant chaque US. Un prérequis fonctionnel peut être représenté par un résultat enregistré pour un essai isolé. Pour la validation du lot, exercer aussi le parcours réel entre ces US.

## Contrôles à lancer après implémentation

Depuis la racine du dépôt, commencer par le test ciblé puis les vues. Vérifier le nombre de tests sélectionnés. Un filtre qui ne sélectionne aucun test ne valide rien.

```sh
INSER_HARNESS=mock cargo test --locked -p inser-agents --lib -- store::tests::missions store::tests::goals review::actions usage_summary
INSER_HARNESS=mock cargo test --locked -p inser-agents-ui --lib -- review::agents_tab review::mission_tab
```

Après création de `e2e/3-difficile/D35-comparer-trois-essais.yaml` selon le [guide E2E](../../../../e2e/README.md), vérifier le scénario déclaré puis l’exécuter sur le profil temporaire du lanceur.

```sh
bun test ./e2e/run.test.ts
bun e2e/run.ts liste --harness simulé
bun e2e/run.ts lance --harness simulé --filtre '^D35-'
```

## Essais indépendants

Rejouer les trois scénarios de chaque US en plus de la manipulation indiquée. Comparer les résultats au critère SC lié, vérifier les états de refus et de reprise, puis conserver le verdict par critère.

<a id="us27"></a>

### [US27 · Arrêter un seul sous-agent](spec.md#us27)

Dans le tour 4, simuler deux enfants homonymes et un travailleur. Interrompre le second enfant, passer au tour 5 et rejouer l’ancienne intention. Vérifier les identités visées, les trois retours possibles et la continuité du parent.

[AC-27.1 à .3 et SC-027](spec.md#us27) · [Effets attendus](contracts/orchestration.md#us27) · [T137 à T140](tasks.md#us27)

<a id="us28"></a>

### [US28 · Piloter les départs d’un plan de travailleurs](spec.md#us28)

Simuler A actif, B dépendant et C en attente. Enregistrer une pause, faire échouer A, reprendre puis demander un arrêt global. Annuler une fois, confirmer ensuite et comparer les journaux du coordinateur et des enfants. Refaire avec lecture seule des travailleurs puis sans protocole.

[AC-28.1 à .3 et SC-028](spec.md#us28) · [Effets attendus](contracts/orchestration.md#us28) · [T141 à T144](tasks.md#us28)

<a id="us29"></a>

### [US29 · Borner et vérifier un objectif persistant](spec.md#us29)

Définir deux continuations au maximum après le premier tour. Simuler échec, réussite puis réussite ancienne sur une autre version. Rejouer avec un profil neuf et un tarif absent. Compter les continuations et conserver la pause après redémarrage.

[AC-29.1 à .3 et SC-029](spec.md#us29) · [Effets attendus](contracts/orchestration.md#us29) · [T145 à T148](tasks.md#us29)

<a id="us30"></a>

### [US30 · Lancer une consigne sur plusieurs moteurs](spec.md#us30)

Figer A, B et C sur un même commit. Déplacer la branche courante avant le départ de C. Simuler un échec sur B puis un double clic sur la reprise. Contrôler les racines, la consigne et les identifiants de chaque tentative.

[AC-30.1 à .3 et SC-030](spec.md#us30) · [Effets attendus](contracts/orchestration.md#us30) · [T149 à T153](tasks.md#us30)

<a id="us31"></a>

### [US31 · Comparer les preuves de chaque essai](spec.md#us31)

Charger trois résultats, un coût absent, un test non lancé et deux commandes différentes. Modifier un fichier après le test de A. Contrôler les indications d’ancienneté, le tri et les totaux après une relance.

[AC-31.1 à .3 et SC-031](spec.md#us31) · [Effets attendus](contracts/orchestration.md#us31) · [T154 à T157](tasks.md#us31)

<a id="us32"></a>

### [US32 · Appliquer une solution et conserver les autres](spec.md#us32)

Marquer A favori puis choisir B dans une seconde fenêtre. Refuser l’ancien aperçu, accepter B après relecture et couper l’accusé. Vérifier le diff du projet, l’absence d’application de A et les trois worktrees intacts.

[AC-32.1 à .3 et SC-032](spec.md#us32) · [Effets attendus](contracts/orchestration.md#us32) · [T158 à T161](tasks.md#us32)

<a id="us33"></a>

### [US33 · Vérifier et assembler des contributions complémentaires](spec.md#us33)

Simuler deux producteurs changeant la même ligne et un consommateur. Résoudre le conflit par une nouvelle tentative, rendre son premier contrôle obsolète puis vérifier le résultat assemblé. Couper la réponse après création et confirmer l’unicité de la copie.

[AC-33.1 à .3 et SC-033](spec.md#us33) · [Effets attendus](contracts/orchestration.md#us33) · [T162 à T166](tasks.md#us33)

## Preuves et limites

Joindre le tableau des tentatives, les empreintes de base et de fichiers, les commandes de test réellement exécutées et les reçus d’application. Vérifier séparément le chemin sans option expérimentale et celui d’un hôte de recette compatible.
