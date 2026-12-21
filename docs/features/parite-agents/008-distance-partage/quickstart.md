# Recette · Continuer ailleurs et partager un résultat

[Spécification](spec.md) · [Plan](plan.md) · [Tâches](tasks.md) · [Contrats](contracts/partage.md)

## Préparer un essai isolé

Deux hôtes simulés, deux rôles de client, un invité lecteur et un commentateur, une bibliothèque de trois versions et des alertes fictives. Utiliser des données sans identifiant personnel.

Restaurer le jeu de départ avant chaque US. Un prérequis fonctionnel peut être représenté par un résultat enregistré pour un essai isolé. Pour la validation du lot, exercer aussi le parcours réel entre ces US.

## Contrôles à lancer après implémentation

Depuis la racine du dépôt, commencer par le test ciblé puis les vues. Vérifier le nombre de tests sélectionnés. Un filtre qui ne sélectionne aucun test ne valide rien.

```sh
INSER_HARNESS=mock cargo test --locked -p inser-core --lib -- harness:: store::
INSER_HARNESS=mock cargo test --locked -p inser-agents-shell --lib -- session_panel:: board::
```

Après création de `e2e/3-difficile/D38-appareils-et-partage.yaml` selon le [guide E2E](../../../../e2e/README.md), vérifier le scénario déclaré puis l’exécuter sur le profil temporaire du lanceur.

```sh
bun test ./e2e/run.test.ts
bun e2e/run.ts liste --harness simulé
bun e2e/run.ts lance --harness simulé --filtre '^D38-'
```

## Essais indépendants

Rejouer les trois scénarios de chaque US en plus de la manipulation indiquée. Comparer les résultats au critère SC lié, vérifier les états de refus et de reprise, puis conserver le verdict par critère.

<a id="us44"></a>

### [US44 · Rattacher un hôte Agents distant](spec.md#us44)

Configurer deux hôtes factices partageant noms de projet et identifiants de tâche. Utiliser un client desktop et un client web. Déconnecter B pendant une décision, la traiter depuis le premier poste, puis révoquer l’appareil. Vérifier les journaux des deux hôtes.

[AC-44.1 à .3 et SC-044](spec.md#us44) · [Effets attendus](contracts/partage.md#us44) · [T229 à T233](tasks.md#us44)

<a id="us45"></a>

### [US45 · Suivre et décider depuis une application mobile](spec.md#us45)

Sur les plateformes prévues, ouvrir une alerte masquée, passer hors ligne et répondre depuis le poste. Revenir au premier plan puis traiter une autre demande depuis le mobile. Vérifier le nombre de décisions, la confidentialité de l’alerte et l’accès retiré.

[AC-45.1 à .3 et SC-045](spec.md#us45) · [Effets attendus](contracts/partage.md#us45) · [T234 à T239](tasks.md#us45)

<a id="us46"></a>

### [US46 · Conserver une bibliothèque de résultats versionnés](spec.md#us46)

Enregistrer les versions 1 et 2, archiver le fil puis restaurer la 1. Comparer les empreintes des trois contenus. Simuler deux auteurs sur la même base et un stockage plein avant publication de l’index. Vérifier la dernière version réellement complète.

[AC-46.1 à .3 et SC-046](spec.md#us46) · [Effets attendus](contracts/partage.md#us46) · [T240 à T244](tasks.md#us46)

<a id="us47"></a>

### [US47 · Consulter un document interactif produit par le fil](spec.md#us47)

Ouvrir le même rapport avec deux lecteurs, filtrer différemment, refuser une demande d’outil et remplacer un bloc par un type inconnu. Vérifier les deux exports, la version inchangée et le repli accessible au clavier.

[AC-47.1 à .3 et SC-047](spec.md#us47) · [Effets attendus](contracts/partage.md#us47) · [T245 à T248](tasks.md#us47)

<a id="us48"></a>

### [US48 · Partager une version et recueillir des retours](spec.md#us48)

Partager la version 2 auprès de deux invités fictifs, un lecteur et un commentateur. Publier localement la version 3, dupliquer un commentaire puis révoquer pendant une autre saisie. Vérifier les pages, les pièces, les droits et l’absence de contenu de la version 3.

[AC-48.1 à .3 et SC-048](spec.md#us48) · [Effets attendus](contracts/partage.md#us48) · [T249 à T253](tasks.md#us48)

## Preuves et limites

Conserver une preuve datée par type de client, desktop, Web, téléphone et tablette. Les tests Rust du poste ne qualifient ni les applications installables, ni la révocation réseau, ni le lecteur invité réel. Vérifier chaque client avec son environnement de recette.
