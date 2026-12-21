# Recette · Préparer et vérifier les environnements

[Spécification](spec.md) · [Plan](plan.md) · [Tâches](tasks.md) · [Contrats](contracts/environnements.md)

## Préparer un essai isolé

Deux copies Git jetables et des serveurs locaux témoins. Exercer les refus par doublures système. Les prises réelles se limitent à des fenêtres et appareils de test volontairement choisis, sans interaction simulée sur le poste utilisateur.

Restaurer le jeu de départ avant chaque US. Un prérequis fonctionnel peut être représenté par un résultat enregistré pour un essai isolé. Pour la validation du lot, exercer aussi le parcours réel entre ces US.

## Contrôles à lancer après implémentation

Depuis la racine du dépôt, commencer par le test ciblé puis les vues. Vérifier le nombre de tests sélectionnés. Un filtre qui ne sélectionne aucun test ne valide rien.

```sh
INSER_HARNESS=mock cargo test --locked -p inser-core --lib -- session_panel:: backend::
INSER_HARNESS=mock cargo test --locked -p inser-agents --lib -- review::release_tests review::tabs review::terminals
```

Après création de `e2e/3-difficile/D34-deux-environnements.yaml` selon le [guide E2E](../../../../e2e/README.md), vérifier le scénario déclaré puis l’exécuter sur le profil temporaire du lanceur.

```sh
bun test ./e2e/run.test.ts
bun e2e/run.ts liste --harness simulé
bun e2e/run.ts lance --harness simulé --filtre '^D34-'
```

## Essais indépendants

Rejouer les trois scénarios de chaque US en plus de la manipulation indiquée. Comparer les résultats au critère SC lié, vérifier les états de refus et de reprise, puis conserver le verdict par critère.

<a id="us19"></a>

### [US19 · Travailler sur plusieurs dépôts dans un seul fil](spec.md#us19)

Utiliser API et client avec un fichier du même nom. Tenter un alias de l’API, une racine d’un autre hôte, puis un dossier direct. Refuser l’accès au client et contrôler les deux états Git avant et après publication simulée.

[AC-19.1 à .3 et SC-019](spec.md#us19) · [Effets attendus](contracts/environnements.md#us19) · [T096 à T100](tasks.md#us19)

<a id="us20"></a>

### [US20 · Automatiser les actions d’un projet](spec.md#us20)

Utiliser deux copies et des actions témoins sans accès externe, dont une préparation en échec. Modifier une définition après approbation, déclencher deux fois la création, annuler un nettoyage et contrôler les comptes par copie ainsi que les processus restants.

[AC-20.1 à .3 et SC-020](spec.md#us20) · [Effets attendus](contracts/environnements.md#us20) · [T101 à T104](tasks.md#us20)

<a id="us21"></a>

### [US21 · Libérer un worktree sans perdre son résultat](spec.md#us21)

Préparer une copie fermée propre, un dossier direct et une copie dont un fichier apparaît après aperçu. Simuler un terminal lent puis la perte du reçu. Seule la copie propre et confirmée peut être libérée, avec sa conversation encore visible.

[AC-21.1 à .3 et SC-021](spec.md#us21) · [Effets attendus](contracts/environnements.md#us21) · [T105 à T108](tasks.md#us21)

<a id="us22"></a>

### [US22 · Retrouver les ports du bon worktree sur Mac](spec.md#us22)

Démarrer deux serveurs locaux témoins sur deux copies et un troisième hors projet. Réutiliser le premier port après arrêt de A et contrôler les liens de B, puis simuler le refus du relevé système et une adresse IPv6 locale.

[AC-22.1 à .3 et SC-022](spec.md#us22) · [Effets attendus](contracts/environnements.md#us22) · [T109 à T112](tasks.md#us22)

<a id="us23"></a>

### [US23 · Naviguer dans un aperçu de session](spec.md#us23)

Sur deux serveurs témoins, saisir des valeurs distinctes dans un formulaire, revenir en arrière et changer la largeur. Interrompre le moteur de A puis le restaurer. Vérifier la séparation des états, le focus et l’absence d’interruption de B.

[AC-23.1 à .3 et SC-023](spec.md#us23) · [Effets attendus](contracts/environnements.md#us23) · [T113 à T117](tasks.md#us23)

<a id="us24"></a>

### [US24 · Joindre un élément web et son diagnostic](spec.md#us24)

Sur une page témoin avec un bouton et une erreur réseau, choisir l’élément, changer la taille puis refaire la sélection. Vérifier le masquage d’un paramètre privé, l’arrêt à 30 secondes et le contenu du brouillon après retrait du clip.

[AC-24.1 à .3 et SC-024](spec.md#us24) · [Effets attendus](contracts/environnements.md#us24) · [T118 à T121](tasks.md#us24)

<a id="us25"></a>

### [US25 · Capturer une fenêtre d’application native](spec.md#us25)

Créer deux fenêtres témoins de même titre avec repères différents. Choisir la seconde, masquer un repère et relire le fichier final hors du panneau. Fermer la fenêtre avant une nouvelle capture puis refuser la permission. Contrôler les fichiers temporaires.

[AC-25.1 à .3 et SC-025](spec.md#us25) · [Effets attendus](contracts/environnements.md#us25) · [T122 à T125](tasks.md#us25)

<a id="us26"></a>

### [US26 · Vérifier sur simulateur iOS ou émulateur Android](spec.md#us26)

Tester deux réservations concurrentes d’une même cible, puis une cible iOS et une Android avec orientation différente. Interrompre la connexion et relire les propriétaires. Vérifier que la libération conserve l’appareil déjà allumé au départ.

[AC-26.1 à .3 et SC-026](spec.md#us26) · [Effets attendus](contracts/environnements.md#us26) · [T126 à T130](tasks.md#us26)

## Preuves et limites

Distinguer preuve de routage, preuve visuelle et preuve de nettoyage. Vérifier séparément macOS, la non-régression Windows, la surface intégrée, le simulateur iOS et l’émulateur Android. Une plateforme absente demeure non vérifiée.
