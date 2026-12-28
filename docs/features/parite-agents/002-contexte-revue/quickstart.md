# Recette · Du code au brouillon de revue

[Spécification](spec.md) · [Plan](plan.md) · [Tâches](tasks.md) · [Contrats](contracts/references.md)

## Préparer un essai isolé

Deux dépôts temporaires avec noms de fichiers identiques, un tampon non sauvegardé, deux terminaux, des brouillons antérieurs et une fenêtre détachée. Utiliser uniquement des extraits artificiels.

Restaurer le jeu de départ avant chaque US. Un prérequis fonctionnel peut être représenté par un résultat enregistré pour un essai isolé. Pour la validation du lot, exercer aussi le parcours réel entre ces US.

## Contrôles à lancer après implémentation

Depuis la racine du dépôt, commencer par le test ciblé puis les vues. Vérifier le nombre de tests sélectionnés. Un filtre qui ne sélectionne aucun test ne valide rien.

```sh
INSER_HARNESS=mock cargo test --locked -p inser-agents --lib -- compose:: review::code_lines
INSER_HARNESS=mock cargo test --locked -p inser-agents-ui --lib -- review::diff_list::note thread::
```

Après création de `e2e/3-difficile/D32-revue-multi-fichiers.yaml` selon le [guide E2E](../../../../e2e/README.md), vérifier le scénario déclaré puis l’exécuter sur le profil temporaire du lanceur.

```sh
bun test ./e2e/run.test.ts
bun e2e/run.ts liste --harness simulé
bun e2e/run.ts lance --harness simulé --filtre '^D32-'
```

## Essais indépendants

Rejouer les trois scénarios de chaque US en plus de la manipulation indiquée. Comparer les résultats au critère SC lié, vérifier les états de refus et de reprise, puis conserver le verdict par critère.

<a id="us07"></a>

### [US07 · Joindre du code et une sortie de terminal](spec.md#us07)

Dans Editor, sélectionner cinq lignes non sauvegardées contenant des accents. Dans le terminal, ne prendre que deux lignes d’erreur. Retirer un témoin sensible, relancer et comparer la charge envoyée à l’aperçu. Refaire avec un extrait de 32 Kio plus un octet.

[AC-07.1 à .3 et SC-007](spec.md#us07) · [Effets attendus](contracts/references.md#us07) · [T036 à T039](tasks.md#us07)

<a id="us08"></a>

### [US08 · Citer une réponse, un fil ou une PR](spec.md#us08)

Préparer deux titres identiques dans des projets distincts, un message Markdown et une URL de PR. Citer trois mots du second fil, joindre la PR puis changer sa tête et retirer une pièce. Comparer les sources ouvertes et la demande finale.

[AC-08.1 à .3 et SC-008](spec.md#us08) · [Effets attendus](contracts/references.md#us08) · [T040 à T043](tasks.md#us08)

<a id="us09"></a>

### [US09 · Choisir la base et la présentation du diff](spec.md#us09)

Créer une base, deux commits divergents, un renommage, une suppression et une modification locale. Conserver les lignes attendues pour chaque portée. Inverser les réponses de deux lectures et vérifier les deux mises en page avec un fichier binaire et un bloc omis.

[AC-09.1 à .3 et SC-009](spec.md#us09) · [Effets attendus](contracts/references.md#us09) · [T044 à T047](tasks.md#us09)

<a id="us10"></a>

### [US10 · Envoyer un lot de remarques multi-lignes](spec.md#us10)

Annoter les lignes 8–12 à droite puis 22–20 à gauche d’un autre fichier. Ajouter la sortie du test et retirer la première note. Après relance, déplacer la seconde plage et vérifier que l’envoi attend son rattachement. Contrôler le contenu exact d’un unique appel.

Sélectionner ensuite une plage qui traverse un bloc omis. Elle est refusée avec ses parties et « Charger les lignes masquées ». Le chargement lit le bloc dans le dépôt local, à la base pour le côté avant ou au dernier point pour le côté après, sans rien écrire. Un dépôt non local, une révision absente ou un diff qui change pendant la lecture sont refusés avec leur motif, et la scission reste proposée.

[AC-10.1 à .3 et SC-010](spec.md#us10) · [Effets attendus](contracts/references.md#us10) · [T048 à T051](tasks.md#us10)

## Preuves et limites

Fournir avant et après relance le texte exact attendu, le texte réellement admis par le double et deux captures du diff à largeurs différentes. Exclure les données de travail réelles.
