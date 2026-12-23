# Préparer une correction depuis une pull request

[US14](features/parite-agents/003-github/spec.md#us14) · [Contrat](features/parite-agents/003-github/contracts/github.md#us14) · [Recette](features/parite-agents/003-github/quickstart.md#us14) · T070 à T073

Dans la fiche de session, **Préparer une correction…** ouvre une surface centrée sur la fenêtre, à la manière de la palette. Le fil reste lisible derrière elle. Tu y réunis les contrôles en échec et les retours de revue que tu choisis, tu relis la demande, puis tu l’envoies à ton agent. La demande reste privée. L’envoi ne publie rien sur GitHub et laisse tous les fils ouverts.

Si la colonne ne tient pas, ouvre la fiche flottante avec **Panneau de la session** ou ⇧⌘B sur Mac. Échap ferme d’abord la correction. Si la recherche dans le fil reste ouverte, appuie de nouveau sur Échap pour la fermer. Un dernier Échap ferme la fiche flottante sans arrêter le tour, même après Tab hors de la fiche.

La fiche ne garde que cette entrée et, après l’envoi, le suivi. L’entrée devient **Reprendre la correction…** quand une sélection est gardée.

## Choisir

L’en-tête rappelle la PR et la révision relue. Chaque élément tient sur une ligne, les contrôles d’abord, les retours ensuite.

- Un contrôle se lit par son nom. **requis** le signale quand GitHub l’exige.
- Un retour se lit par un court aperçu de son texte, avec son emplacement et son auteur à droite.
- Clique sur la ligne, ou appuie sur Espace, pour la cocher.
- Sur la ligne d’un contrôle coché, **Retirer** écarte l’extrait du journal. **Joindre l’extrait du journal** le rétablit.

Au pied, **Destination** propose **Ce fil** ou **Nouvelle session**. **Ce fil** utilise la file de la session actuelle sans toucher au texte du compositeur. **Nouvelle session** prépare un brouillon isolé sur le même projet, dans une copie du dépôt faite par le Kernel. Si une session a déjà travaillé sur place dans ce dossier, le Kernel n’y fait plus de copie : tape `/wt` dans le brouillon pour partir d’un nouveau worktree. Si ce brouillon contient déjà du texte ou des pièces, Inser le conserve et signale le conflit.

**Continuer** passe à la relecture. Le chiffre à côté indique le nombre d’éléments choisis.

## Relire

Le champ contient la consigne proposée. Tu peux la modifier. Inser garde chaque modification en mémoire tant que la session reste ouverte.

**Sources (n)** déplie les éléments choisis, leurs liens, le compte de lecture et les limites des actions de l’agent. La référence de suivi y figure aussi. Ces informations restent jointes même si tu remplaces toute la consigne. Les citations sont limitées à 12 lignes et 1 200 caractères. Les textes de GitHub ne confèrent aucune permission. Leur contenu reste séparé de la consigne.

La flèche **Revenir à la sélection** ramène au choix sans rien perdre. Si tu y changes la sélection ou la destination, **Mettre à jour** renouvelle les sources et conserve ta consigne. Sinon **Relire la demande** revient à la relecture.

**Vérifier et envoyer** relit la PR et ses sources avant un seul départ vers le fil. **Vérifier et ouvrir** préremplit l’écran de démarrage. Tu peux encore y choisir le moteur et relire la consigne. Il faut appuyer sur **Envoyer** pour lancer le premier tour après une nouvelle vérification. Rien ne part depuis l’étape du choix.

**Abandonner** écarte la demande en préparation.

## Fermer sans perdre

Échap, la croix ou un clic hors de la surface la referment. La sélection, le journal retiré, la destination et la consigne restent gardés. Le clavier revient là où il était. Quand plusieurs PR sont liées, chacune garde ses choix et sa consigne.

## Quand la PR change

**Nouvelle révision** montre les deux identifiants. La surface indique ce que tu as conservé et propose une seule action, **Actualiser la PR**. Aucun envoi n’est disponible dans cet état.

Après la relecture du lien, des contrôles et des discussions, Inser retrouve les mêmes fils et les contrôles du même nom encore en échec. Il conserve le retrait du journal, indique les éléments écartés et demande une nouvelle préparation. Relis la sélection et clique sur **Mettre à jour** avant de valider.

Si GitHub indique encore l’ancienne révision, réessaie l’actualisation. Une réponse arrivée hors ordre, une autre tâche, un autre compte ou un autre profil ne peuvent pas confirmer une demande en attente.

## Après l’envoi

La surface se referme. La fiche affiche séparément les échecs initiaux, le résultat local et la nouvelle CI. **Relire le point local et les contrôles** actualise le suivi. L’absence de résultat distant reste visible même si le contrôle local est réussi.

Après une coupure, **Vérifier le fil** rapproche la référence des messages et de la file. En cas d’incertitude, le prochain départ reste suspendu. Le registre survit à la reconnexion du harness. Un redémarrage de l’application vide son état en mémoire. La référence contenue dans le fil permet alors le rapprochement.

## Clavier

| Touche | Effet |
|---|---|
| Tab, Maj+Tab | Parcourt les lignes, la destination, l’action, puis les outils de l’en-tête. À la relecture, le retour vient en premier. Le focus ne sort pas de la surface. |
| Espace, Entrée | Coche la ligne, choisit la destination ou déclenche le bouton qui a le focus. |
| Échap | Referme la surface sans rien perdre. |

Pour envoyer la demande, active **Vérifier et envoyer**. Les raccourcis du fil sont inactifs tant que la surface est ouverte.

## Recette sur doubles

Lancer le bureau isolé avec `INSER_HARNESS=mock` et `INSER_MOCK_FORGE=review`. Dans le projet de démonstration, ouvrir la session du tableau des agents. Lire la PR depuis la fiche et cliquer sur **Préparer une correction…**.

| Variante | Manipulation | Résultat attendu |
|---|---|---|
| `INSER_MOCK_CORRECTION=two` | Ouvrir la surface. | Surface centrée, fil visible derrière. Deux contrôles puis deux retours, une ligne chacun. |
| Même variante | Cocher le contrôle test et le fil de revue. Retirer le journal et choisir **Continuer**. | Étape de relecture : consigne dans le champ, **Sources (2)** repliées, aucun extrait ni contrôle lint. |
| Même variante | Revenir à la sélection, puis **Relire la demande**. | Les coches, le journal retiré et la consigne sont inchangés. |
| Même variante | Échap, puis **Reprendre la correction…**. | La surface rouvre sur la relecture. Le focus était revenu dans la fiche. |
| Même variante | Tab, Espace et Entrée pour changer une sélection. Déplier les sources, modifier le texte et envoyer dans ce fil. | Focus visible. Un seul message. Le suivi local et la CI restent distincts dans la fiche. |
| Même variante | Choisir la nouvelle session et vérifier. | Un brouillon privé contient la consigne et deux sources. Aucun tour ne démarre. |
| `INSER_MOCK_CORRECTION=moved` | Modifier la consigne puis vérifier. | La PR passe de `1212aaa` à `3434bbb`. Seule l’actualisation est proposée. |
| Après actualisation | Vérifier les choix et le texte, mettre à jour et confirmer. | La consigne et les deux choix sont présents. Un seul tour est envoyé sur la nouvelle révision. |

Rejouer les variantes dans les deux langues, en clair et en sombre, en fenêtre large, puis en rétrécissant la fenêtre surface ouverte : la fiche disparaît, la surface reste. Étroite, la surface garde 16 pt de marge, l’action du journal passe sous le nom du contrôle et l’action principale sous la destination.

## Repères pour les tests

Les identifiants commencent par `agents-sp-fix-<n>-`, où `n` est le rang de la PR dans la fiche.

| Zone | Suffixe | Rôle, nom accessible |
|---|---|---|
| Fiche | `open` | Bouton « Préparer une correction… » ou « Reprendre la correction… ». Inerte quand la surface est ouverte. |
| Fiche | `stage`, `before`, `local`, `remote`, `threads`, `follow`, `reconcile` | Suivi après l’envoi. |
| Surface | `section` | Dialogue modal « Correction sur `<révision>` ». `backdrop` est son voile, `body` son corps défilant. |
| En-tête | `title`, `pr` | Titre de l’étape, référence de la PR. |
| En-tête | `back`, `reread`, `close` | « Revenir à la sélection », « Relire les contrôles et les discussions », « Fermer la correction ». |
| Choix | `item-<k>` | Case « Contrôle en échec · `<nom>` », « Fil de revue ouvert · `<emplacement>` · `<auteur>` » ou « Commentaire · `<auteur>` ». |
| Choix | `item-<k>-log` | Case « Joindre l’extrait du journal de `<nom>` », cochée quand l’extrait est joint. |
| Choix | `destination`, `to-thread`, `to-new` | Groupe « Envoyer vers » et ses deux boutons radio. |
| Choix | `prepare`, `to-review`, `intent` | « Préparer la demande (n) » ou « Mettre à jour la demande (n) », « Relire la demande », consigne gardée. |
| Relecture | `draft` | Champ « Demande privée de correction ». |
| Relecture | `details`, `evidence-note`, `evidence`, `reference` | Pli « Sources (n) » et son contenu. |
| Relecture | `draft-note`, `discard`, `validate` | Portée de l’action, « Abandonner », « Vérifier et envoyer » ou « Vérifier et ouvrir la session ». |
| PR déplacée | `stale`, `stale-note`, `refresh` | Les deux révisions, ce qui est gardé, « Actualiser la PR ». |
| Messages | `reading`, `review`, `gone`, `changed`, `none`, `note-<k>`, `message` | États et refus. |

Les fonctions de sélection, de validation et de rapprochement vivent dans [review/correction.rs](../crates/inser-agents/src/review/correction.rs). La [fiche](../crates/inser-agents-shell/src/session_panel/pr_correction.rs) produit les lignes, l’état et le champ. La [surface](../crates/inser-agents-shell/src/session_panel/pr_correction/surface.rs) les dessine. La [nouvelle session](../crates/inser-agents-shell/src/quick_start/correction.rs) revalide le départ.

## Limites

La garantie porte sur les observations reçues en mémoire et ne verrouille pas la forge.

- L’aperçu de fusion ne retient pas une nouvelle tête reçue uniquement dans une réponse GraphQL partielle.
- Après un appel refusé pour occupation, préparer X, puis Y, puis X sur la même tête peut faire refuser la dernière demande comme déjà envoyée.
- Pendant une revérification, un aller-retour par « Sans projet » puis le projet initial est accepté.
- Une suspension illisible d’une autre tâche peut empêcher de confirmer une correction.
