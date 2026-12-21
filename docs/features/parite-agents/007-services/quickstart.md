# Recette · Continuer en arrière-plan et automatiser

[Spécification](spec.md) · [Plan](plan.md) · [Tâches](tasks.md) · [Contrats](contracts/services.md)

## Préparer un essai isolé

Deux profils temporaires isolés, service factice, horloge contrôlée et client MCP local à permissions limitées. Les événements sont injectés depuis des données artificielles. Aucune règle réelle, aucun envoi à un service tiers.

Restaurer le jeu de départ avant chaque US. Un prérequis fonctionnel peut être représenté par un résultat enregistré pour un essai isolé. Pour la validation du lot, exercer aussi le parcours réel entre ces US.

## Contrôles à lancer après implémentation

Depuis la racine du dépôt, commencer par le test ciblé puis les vues. Vérifier le nombre de tests sélectionnés. Un filtre qui ne sélectionne aucun test ne valide rien.

```sh
INSER_HARNESS=mock cargo test --locked -p inser-core --lib -- harness::
INSER_HARNESS=mock cargo test --locked -p inser-agents --lib -- settings::schedules store::tests::queue_recovery
```

Après création de `e2e/3-difficile/D37-service-et-declencheurs.yaml` selon le [guide E2E](../../../../e2e/README.md), vérifier le scénario déclaré puis l’exécuter sur le profil temporaire du lanceur.

```sh
bun test ./e2e/run.test.ts
bun e2e/run.ts liste --harness simulé
bun e2e/run.ts lance --harness simulé --filtre '^D37-'
```

## Essais indépendants

Rejouer les trois scénarios de chaque US en plus de la manipulation indiquée. Comparer les résultats au critère SC lié, vérifier les états de refus et de reprise, puis conserver le verdict par critère.

<a id="us39"></a>

### [US39 · Laisser un tour actif après avoir quitté Inser](spec.md#us39)

Préparer deux profils de test et un tour long déterministe. Fermer complètement le client du profil persistant et ouvrir deux clients. Vérifier propriétaire unique, continuité et permission en attente. Arrêter proprement puis répéter en mode lié et avec un service interrompu.

[AC-39.1 à .3 et SC-039](spec.md#us39) · [Effets attendus](contracts/services.md#us39) · [T199 à T203](tasks.md#us39)

<a id="us40"></a>

### [US40 · Programmer une tâche récurrente bornée](spec.md#us40)

Utiliser une horloge contrôlée en Europe/Paris à 02 h 30 sur les deux transitions saisonnières. Vérifier une omission et un seul départ lors de l’heure double. Rejouer avec un hôte arrêté, un chevauchement, une règle modifiée et trois échecs consécutifs.

[AC-40.1 à .3 et SC-040](spec.md#us40) · [Effets attendus](contracts/services.md#us40) · [T204 à T208](tasks.md#us40)

<a id="us41"></a>

### [US41 · Déclencher un travail depuis un événement](spec.md#us41)

Injecter trois copies d’un même échec GitHub puis des événements fictifs Linear et Slack, un webhook périmé et une boucle. Couper après enregistrement et avant admission. Contrôler une préparation par identité autorisée, aucune publication et l’arrêt après révocation.

[AC-41.1 à .3 et SC-041](spec.md#us41) · [Effets attendus](contracts/services.md#us41) · [T209 à T213](tasks.md#us41)

<a id="us42"></a>

### [US42 · Exposer en lecture un serveur MCP d’Inser](spec.md#us42)

Associer deux clients fictifs à des projets disjoints et paginer les résultats. Retirer un droit avant la page suivante. Contrôler l’absence de données croisées, la neutralité d’un refus et le maintien des sessions locales.

[AC-42.1 à .3 et SC-042](spec.md#us42) · [Effets attendus](contracts/services.md#us42) · [T214 à T218](tasks.md#us42)

<a id="us43"></a>

### [US43 · Créer, suivre et guider une session depuis MCP](spec.md#us43)

Envoyer trois fois une création avec même clé, puis une version différente. Approuver localement une seule création, changer de tour avant le guidage et révoquer avant l’arrêt. Vérifier un seul départ, les refus précis et la trace d’origine.

[AC-43.1 à .3 et SC-043](spec.md#us43) · [Effets attendus](contracts/services.md#us43) · [T219 à T222](tasks.md#us43)

## Preuves et limites

Prouver l’identité du propriétaire, le nombre d’admissions et le traitement de chaque créneau. Le test simulé d’interface doit être complété par une vraie fermeture du processus client sur profil isolé. Vérifier l’arrêt du service de test et l’absence de tâche résiduelle.
