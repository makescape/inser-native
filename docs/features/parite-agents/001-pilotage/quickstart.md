# Recette · Piloter un tour et reprendre le fil

[Spécification](spec.md) · [Plan](plan.md) · [Tâches](tasks.md) · [Contrats](contracts/pilotage.md)

## Préparer un essai isolé

Deux fenêtres sur une même tâche, une file contenant un message, trois tours terminés et un moteur simulé paramétrable. Prévoir un profil Kernel compatible et un profil sans guidage.

Restaurer le jeu de départ avant chaque US. Un prérequis fonctionnel peut être représenté par un résultat enregistré pour un essai isolé. Pour la validation du lot, exercer aussi le parcours réel entre ces US.

## Contrôles à lancer après implémentation

Depuis la racine du dépôt, commencer par le test ciblé puis les vues. Vérifier le nombre de tests sélectionnés. Un filtre qui ne sélectionne aucun test ne valide rien.

```sh
INSER_HARNESS=mock cargo test --locked -p inser-agents --lib -- store::tests::queue_recovery store::tests::turns store::tests::relay thread::context_usage
INSER_HARNESS=mock cargo test --locked -p inser-agents-ui --lib -- thread::
```

Après création de `e2e/3-difficile/D31-pilotage-du-tour.yaml` selon le [guide E2E](../../../../e2e/README.md), vérifier le scénario déclaré puis l’exécuter sur le profil temporaire du lanceur.

```sh
bun test ./e2e/run.test.ts
bun e2e/run.ts liste --harness simulé
bun e2e/run.ts lance --harness simulé --filtre '^D31-'
```

## Essais indépendants

Rejouer les trois scénarios de chaque US en plus de la manipulation indiquée. Comparer les résultats au critère SC lié, vérifier les états de refus et de reprise, puis conserver le verdict par critère.

<a id="us01"></a>

### [US01 · Guider le tour en cours](spec.md#us01)

Configurer le tour 7 de A avec B en attente. Tester les six réponses puis un passage au tour 8 et une perte après réception. Compter les appels de guidage, d’arrêt et de nouvel envoi. Répéter avec 16 384 puis 16 385 octets et un moteur absent de la liste.

[AC-01.1 à .3 et SC-001](spec.md#us01) · [Effets attendus](contracts/pilotage.md#us01) · [T004 à T007](tasks.md#us01)

<a id="us02"></a>

### [US02 · Décider sur la version exacte du plan](spec.md#us02)

Ouvrir le plan A dans deux fenêtres. Demander une révision dans une fenêtre puis approuver l’ancien plan dans l’autre. Vérifier la révision unique en Plan. Approuver ensuite B une fois. Rejouer avec des notes accentuées de 4 096 et 4 097 octets.

[AC-02.1 à .3 et SC-002](spec.md#us02) · [Effets attendus](contracts/pilotage.md#us02) · [T008 à T011](tasks.md#us02)

<a id="us03"></a>

### [US03 · Réduire le contexte à la demande](spec.md#us03)

Préparer une mesure de 900 sur 1 000, un brouillon et un fichier témoin. Après réduction simuler 400 sur 1 000, puis une mesure absente et un refus sur session active. Vérifier respectivement le gain de 500, l’état inconnu et l’absence de mutation.

[AC-03.1 à .3 et SC-003](spec.md#us03) · [Effets attendus](contracts/pilotage.md#us03) · [T012 à T015](tasks.md#us03)

<a id="us04"></a>

### [US04 · Prévisualiser un relais entre moteurs ou comptes](spec.md#us04)

Créer deux comptes fictifs, deux messages en file et un résumé trop long. Comparer les éléments annoncés au message admis. Modifier le compte dans la seconde fenêtre, vérifier l’invalidation, puis refaire le parcours de relais après quota et annuler.

[AC-04.1 à .3 et SC-004](spec.md#us04) · [Effets attendus](contracts/pilotage.md#us04) · [T016 à T020](tasks.md#us04)

<a id="us05"></a>

### [US05 · Annuler et rétablir un tour](spec.md#us05)

Constituer trois tours et un quatrième texte non envoyé. Relever l’ordre et les empreintes des fichiers. Annuler puis rétablir. Refaire avec une perte d’accusé puis une nouvelle consigne. Aucun deuxième retrait n’est permis.

[AC-05.1 à .3 et SC-005](spec.md#us05) · [Effets attendus](contracts/pilotage.md#us05) · [T021 à T024](tasks.md#us05)

<a id="us06"></a>

### [US06 · Modifier depuis un message choisi](spec.md#us06)

Créer quatre tours et deux états du même fichier, avec un fichier non suivi. Reprendre le deuxième message une fois par option. Contrôler le contenu de la variante et de la source puis retirer le point attendu pour vérifier le repli explicite.

[AC-06.1 à .3 et SC-006](spec.md#us06) · [Effets attendus](contracts/pilotage.md#us06) · [T025 à T029](tasks.md#us06)

## Preuves et limites

Conserver les identifiants de tour et de plan, le nombre de commandes et les empreintes des fichiers. Pour le guidage, une réponse positive du double ne dispense pas de vérifier Codex et Claude séparément sur compte de test autorisé.
