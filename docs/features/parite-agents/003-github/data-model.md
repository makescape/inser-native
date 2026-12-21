# Données · Terminer une revue GitHub

[Spécification](spec.md) · [Plan](plan.md) · [Contrats](contracts/github.md)

## Sources de vérité

GitHub fait foi pour la PR et ses actions publiques. Le journal de publication fait foi pour l’effet local connu. Le rattachement, l’état de suivi et les brouillons restent propres au profil. Un contrôle distant ne vaut jamais test local.

## Entités et invariants

### Liaison de PR · [US11](spec.md#us11)

Hôte, compte, tâche, dépôt de base, numéro, dépôt source, référence source, tête et base observées, provenance de la liaison et date. Une tâche peut référencer plusieurs PR, une seule fiche active par dépôt et fenêtre.

[Opérations et erreurs](contracts/github.md#us11)

### Observation de contrôle · [US12](spec.md#us12)

Identité de PR, tête observée, révision réellement testée, contrôle, exécution, tentative, état, conclusion, caractère requis éventuel et URL. Une observation périmée reste historique.

[Opérations et erreurs](contracts/github.md#us12)

### Discussion de revue · [US13](spec.md#us13)

PR, identifiant du fil, auteur affichable, type, dernier événement, état résolu ou ancien, chemin, côté, plage et révision d’origine si connue. Les conflits et la fusionnabilité appartiennent à la PR.

[Opérations et erreurs](contracts/github.md#us13)

### Demande de correction privée · [US14](spec.md#us14)

Liaison et tête de départ, identifiants des contrôles et discussions retenus, citations expurgées, destination, brouillon et admission éventuelle. Distinguer le commit testé à distance et le point local vérifié.

[Opérations et erreurs](contracts/github.md#us14)

### Reçu de publication · [US15](spec.md#us15)

Tâche, point de sauvegarde, branche proposée, dépôt distant, commit effectivement poussé, lien éventuel et état de création de PR. Les reçus des étapes réussies survivent aux échecs suivants.

[Opérations et erreurs](contracts/github.md#us15)

### Intention de revue publique · [US16](spec.md#us16)

Compte, PR, tête relue, verdict, corps, commentaires qualifiés et état local ou publié. Chaque réponse et résolution conserve sa propre identité distante et son propre reçu.

[Opérations et erreurs](contracts/github.md#us16)

### Confirmation de fusion · [US17](spec.md#us17)

PR, compte, branche de base et révision relues, tête consentie, règles observées, stratégie, message et empreinte de confirmation. États distincts pour attente, en file, fusionnée, refusée et à vérifier.

[Opérations et erreurs](contracts/github.md#us17)

### Couche de pile · [US18](spec.md#us18)

Dépôt et PR, parent confirmé ou déduit, base et tête, verdict, causes de blocage. Une pile ordonnée est une projection recalculée des relations, avec détection des cycles.

[Opérations et erreurs](contracts/github.md#us18)

## Relations

Une PR peut avoir plusieurs liaisons, chaque liaison est qualifiée par tâche et dépôt. Un contrôle cible une révision, une discussion peut viser une ancienne révision. Une décision publique ne couvre qu’une intention et une tête. Les parents d’une pile doivent former un graphe sans cycle.

## Persistance et reprise

À chaque changement de tête, conserver les anciennes preuves avec leur version et invalider les confirmations. Les données en cache portent une date et un compte. Révoquer leur lecture au changement de compte. Après interruption, réconcilier reçus et forge avant tout nouvel effet.
