# Recette · Terminer une revue GitHub

[Spécification](spec.md) · [Plan](plan.md) · [Tâches](tasks.md) · [Contrats](contracts/github.md)

## Préparer un essai isolé

Construire une forge factice avec des reçus de publication, deux branches, un fork, une file de fusion et une horloge contrôlée. Séparer le journal des lectures de celui des mutations. Ne connecter aucun dépôt utilisateur.

Restaurer le jeu de départ avant chaque US. Un prérequis fonctionnel peut être représenté par un résultat enregistré pour un essai isolé. Pour la validation du lot, exercer aussi le parcours réel entre ces US.

## Contrôles à lancer après implémentation

Depuis la racine du dépôt, commencer par le test ciblé puis les vues. Vérifier le nombre de tests sélectionnés. Un filtre qui ne sélectionne aucun test ne valide rien.

```sh
INSER_HARNESS=mock cargo test --locked -p inser-core --lib -- session_panel::
INSER_HARNESS=mock cargo test --locked -p inser-agents --lib -- review::actions review::links compose::drafts
```

Après création de `e2e/3-difficile/D33-revue-github.yaml` selon le [guide E2E](../../../../e2e/README.md), vérifier le scénario déclaré puis l’exécuter sur le profil temporaire du lanceur.

```sh
bun test ./e2e/run.test.ts
bun e2e/run.ts liste --harness simulé
bun e2e/run.ts lance --harness simulé --filtre '^D33-'
```

## Essais indépendants

Rejouer les trois scénarios de chaque US en plus de la manipulation indiquée. Comparer les résultats au critère SC lié, vérifier les états de refus et de reprise, puis conserver le verdict par critère.

<a id="us11"></a>

### [US11 · Lier la bonne PR à la session](spec.md#us11)

Dans une forge simulée, préparer le projet principal avec PR 4, sa copie avec PR 12 et un fork proposant aussi 12. Vérifier la priorité du reçu puis du choix manuel. Couper la lecture, changer de compte, délier et rouvrir.

[AC-11.1 à .3 et SC-011](spec.md#us11) · [Effets attendus](contracts/github.md#us11) · [T058 à T061](tasks.md#us11)

<a id="us12"></a>

### [US12 · Suivre la CI sur la révision courante](spec.md#us12)

Simuler A rouge, une tentative verte tardive sur A, B sans résultat puis B en échec. Injecter trois fois la même transition et une limitation de lecture. Compter une alerte par véritable échec, vérifier les liens de run et l’arrêt des lectures.

[AC-12.1 à .3 et SC-012](spec.md#us12) · [Effets attendus](contracts/github.md#us12) · [T062 à T065](tasks.md#us12)

<a id="us13"></a>

### [US13 · Lire les discussions et les conflits](spec.md#us13)

Répartir quatre retours sur deux pages. Refuser la seconde page puis l’autoriser avec une réponse modifiée et un fichier renommé. Contrôler le compteur, la mention partielle, l’ouverture du bon côté et le brouillon toujours présent.

[AC-13.1 à .3 et SC-013](spec.md#us13) · [Effets attendus](contracts/github.md#us13) · [T066 à T069](tasks.md#us13)

<a id="us14"></a>

### [US14 · Préparer et vérifier une correction depuis la PR](spec.md#us14)

Sélectionner un test sur deux et une discussion, retirer l’extrait de log et inspecter la charge privée. Simuler une tête modifiée puis un accusé perdu. Vérifier un seul tour après revalidation et aucune mutation de forge, même quand les tests locaux passent.

[AC-14.1 à .3 et SC-014](spec.md#us14) · [Effets attendus](contracts/github.md#us14) · [T070 à T073](tasks.md#us14)

<a id="us15"></a>

### [US15 · Publier un brouillon et compléter la PR](spec.md#us15)

Simuler l’option coupée, une URL de comparaison et un commit déjà poussé dont la création de PR a échoué. Reprendre uniquement la création, relire la PR puis confirmer son passage à prête. Vérifier les compteurs d’effets de chaque étape.

[AC-15.1 à .3 et SC-015](spec.md#us15) · [Effets attendus](contracts/github.md#us15) · [T074 à T077](tasks.md#us15)

<a id="us16"></a>

### [US16 · Publier une revue et traiter une discussion](spec.md#us16)

Créer une note privée et deux notes publiques sur une forge factice. Simuler une approbation par l’auteur puis par un autre compte autorisé. Couper la réponse après la deuxième note et après une résolution. Vérifier que le brouillon privé reste local.

[AC-16.1 à .3 et SC-016](spec.md#us16) · [Effets attendus](contracts/github.md#us16) · [T078 à T081](tasks.md#us16)

<a id="us17"></a>

### [US17 · Fusionner en squash sur une tête vérifiée](spec.md#us17)

Utiliser une PR de trois commits, changer sa tête juste après l’aperçu puis refuser le squash côté forge. Simuler ensuite mise en file, réponse perdue et reçu final. Vérifier que la cible ne gagne qu’un commit et que la branche source demeure.

[AC-17.1 à .3 et SC-017](spec.md#us17) · [Effets attendus](contracts/github.md#us17) · [T082 à T085](tasks.md#us17)

<a id="us18"></a>

### [US18 · Gérer une pile de PR dépendantes](spec.md#us18)

Créer une chaîne de trois PR dont la première est rouge. Tester un second parent possible et un cycle. Résoudre puis fusionner la première en simulation. Vérifier le recalcul du diff de la seconde, sans modification de la troisième.

[AC-18.1 à .3 et SC-018](spec.md#us18) · [Effets attendus](contracts/github.md#us18) · [T086 à T089](tasks.md#us18)

## Preuves et limites

Archiver les révisions lues et les compteurs d’effets du double. Pour une intégration réelle ultérieure, exiger un dépôt jetable autorisé et un accord spécifique avant tout push, avis public ou squash. Une lecture sur GitHub ne valide pas les mutations.
