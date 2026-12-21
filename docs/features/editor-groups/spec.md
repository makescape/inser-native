# Spec - Groupes d'éditeurs et glisser-déposer

- **Slug :** editor-groups
- **Date :** 2026-11-29
- **Statut :** Approuvée (gate tenue de façon autonome : l'utilisateur a donné un accès complet et demandé de ne pas être interrogé)

## Contexte

inser n'a qu'**un seul éditeur** : un fichier visible à la fois, les onglets dans la barre de titre, et une poignée `⠿` dans l'en-tête du fichier qui ne fait rien. Pour comparer deux fichiers, lire un test à côté du code qu'il teste ou garder une API ouverte pendant qu'on écrit son client, il faut basculer d'onglet en onglet.

VS Code, Cursor ou Zed découpent le corps en **groupes d'éditeurs** que l'on compose par glisser-déposer. inser doit le permettre, en restant sobre : un groupe est un panneau comme les autres, chacun avec ses onglets.

L'utilisateur a choisi **des onglets par groupe**, placés dans l'en-tête du groupe. Il demande aussi un curseur de souris cohérent : une main sur tout ce qui se clique, une main qui saisit sur ce qui se glisse.

## User stories

- **US-1** - En tant que développeur, je veux **diviser l'éditeur en plusieurs groupes** (côte à côte ou l'un au-dessus de l'autre), chacun avec ses onglets, pour voir plusieurs fichiers en même temps.
- **US-2** - En tant que développeur, je veux **glisser un onglet** vers un autre groupe ou vers un bord pour créer un groupe, pour composer ma disposition à la souris.
- **US-3** - En tant que développeur, je veux **glisser un groupe entier** par sa poignée `⠿`, pour le déplacer ou le fusionner avec un autre.
- **US-4** - En tant que développeur, je veux **ouvrir le même fichier dans deux groupes**, pour en voir deux endroits à la fois, chaque vue gardant son curseur et son défilement.
- **US-5** - En tant que développeur au clavier, je veux **diviser, changer de groupe, déplacer un onglet et fermer un groupe sans la souris**.
- **US-6** - En tant que développeur, je veux **retrouver ma disposition** au prochain lancement du workspace.
- **US-7** - En tant qu'utilisateur, je veux que **le pointeur de la souris indique ce qui se clique et ce qui se glisse**.

## Parcours : glisser un onglet

```mermaid
flowchart TD
    grab(["Appui sur un onglet du groupe A"]) --> move{"Déplacement > 4 px ?"}
    move -- "non : simple clic" --> activate["Onglet activé (AC-2.8)"]
    move -- "oui" --> ghost["Fantôme de l'onglet sous le pointeur<br/>curseur « grabbing »"]
    ghost --> over{"Au-dessus de…"}
    over -- "barre d'onglets de B" --> marker["Repère d'insertion (AC-2.1)"]
    over -- "bord de B (25 %)" --> edge["Aperçu du nouveau groupe (AC-2.2)"]
    over -- "centre de B" --> center["B mis en évidence (AC-2.3)"]
    over -- "hors des groupes" --> none["Aucune zone : dépôt sans effet (AC-2.6)"]
    marker --> drop{"Relâché"}
    edge --> drop
    center --> drop
    none --> drop
    drop -- "Échap avant (AC-2.7)" --> cancel["Rien ne change"]
    drop -- "sans Ctrl" --> moved["Onglet déplacé ; A fermé s'il est vide (AC-2.5)"]
    drop -- "avec Ctrl (AC-4.1)" --> copied["Fichier ouvert aussi dans la cible"]
```

## Critères d'acceptation

### US-1 - Groupes

- **AC-1.1** - Un groupe par défaut
  - Étant donné un workspace ouvert
  - Quand rien n'a été divisé
  - Alors l'éditeur est un seul groupe, dont l'en-tête montre la poignée `⠿`, les onglets, puis le fil d'Ariane du fichier actif sur une seconde ligne ; la barre de titre ne montre plus d'onglets
- **AC-1.2** - Diviser
  - Étant donné un groupe avec un fichier actif
  - Quand j'utilise « Diviser l'éditeur à droite » (Ctrl+\) ou « Diviser l'éditeur en bas »
  - Alors un nouveau groupe apparaît du côté demandé, ouvert sur le même fichier, et il reçoit le focus
- **AC-1.3** - Onglets d'un groupe
  - Étant donné plusieurs groupes
  - Quand j'ouvre un fichier (explorateur, palette, recherche, aller à la définition…)
  - Alors il s'ouvre dans le **groupe actif** (celui qui a le focus en dernier), ou y est activé s'il y est déjà
- **AC-1.4** - Redimensionner
  - Étant donné deux groupes côte à côte
  - Quand je glisse l'interstice qui les sépare
  - Alors leurs tailles changent avec le pointeur, sans descendre sous la taille minimale d'un groupe (240 × 120 px)
- **AC-1.5** - Fermer un groupe
  - Étant donné plusieurs groupes
  - Quand je clique le `×` de l'en-tête d'un groupe (ou Ctrl+K W)
  - Alors ses onglets sont fermés, avec confirmation si l'un d'eux a des modifications non enregistrées, et l'espace revient aux groupes voisins
- **AC-1.6** - Dernier onglet
  - Étant donné un groupe qui n'est pas le seul
  - Quand je ferme son dernier onglet
  - Alors le groupe disparaît ; le dernier groupe restant, lui, reste affiché vide
- **AC-1.7** - Place insuffisante
  - Étant donné un groupe trop petit pour être coupé en deux au-dessus de la taille minimale
  - Quand je demande à le diviser (commande ou dépôt sur un bord)
  - Alors la division n'a pas lieu (le bord n'est pas proposé comme zone de dépôt)
- **AC-1.8** - Onglets ambigus
  - Étant donné deux onglets de même nom venant de dossiers différents dans un même groupe
  - Quand je regarde l'en-tête du groupe
  - Alors chaque onglet porte le nom de son dossier, comme aujourd'hui dans la barre de titre

### US-2 - Glisser un onglet

- **AC-2.1** - Vers une barre d'onglets
  - Étant donné deux groupes A et B
  - Quand je glisse un onglet de A dans la barre d'onglets de B
  - Alors un repère montre la position d'insertion, et au relâchement l'onglet quitte A et prend cette position dans B, actif
- **AC-2.2** - Vers un bord
  - Étant donné un groupe B
  - Quand je glisse un onglet sur le quart gauche, droit, haut ou bas de B
  - Alors un rectangle translucide montre la place du nouveau groupe, et au relâchement un groupe est créé de ce côté de B avec cet onglet
- **AC-2.3** - Vers le centre
  - Étant donné un groupe B
  - Quand je relâche un onglet au centre de B
  - Alors l'onglet est déplacé à la fin des onglets de B, actif
- **AC-2.4** - Dans le même groupe
  - Étant donné un groupe à plusieurs onglets
  - Quand je glisse un onglet dans sa propre barre
  - Alors il change de place (réordonnement) ; le relâcher sur un bord de son propre groupe le sépare dans un nouveau groupe si le groupe a d'autres onglets
- **AC-2.5** - Groupe vidé
  - Étant donné un groupe A qui n'a qu'un onglet
  - Quand je déplace cet onglet ailleurs
  - Alors A disparaît
- **AC-2.6** - Dépôt hors zone
  - Étant donné un onglet en cours de glisser
  - Quand je le relâche hors de tout groupe (barre de titre, panneau latéral, barre d'état)
  - Alors rien ne change
- **AC-2.7** - Annuler
  - Étant donné un onglet en cours de glisser
  - Quand j'appuie sur Échap
  - Alors le glisser s'arrête et rien ne change
- **AC-2.8** - Clic et clic milieu préservés
  - Étant donné un onglet
  - Quand je clique sans déplacer le pointeur de plus de 4 px, ou que je le clique avec le bouton du milieu
  - Alors il est activé, ou fermé, comme aujourd'hui
- **AC-2.9** - Depuis l'explorateur
  - Étant donné un fichier dans l'explorateur
  - Quand je le glisse sur une barre d'onglets, un bord ou le centre d'un groupe
  - Alors il s'ouvre à cet endroit, avec les mêmes règles que pour un onglet (un dossier ne se glisse pas vers l'éditeur)

### US-3 - Glisser un groupe

- **AC-3.1** - Déplacer un groupe
  - Étant donné trois groupes A, B, C
  - Quand je glisse la poignée `⠿` de A sur le bord droit de C
  - Alors A est retiré de sa place et réapparaît à droite de C, avec tous ses onglets et son onglet actif
- **AC-3.2** - Fusionner
  - Étant donné deux groupes A et B
  - Quand je relâche la poignée de A au centre de B
  - Alors les onglets de A rejoignent ceux de B (sans doublon) et A disparaît
- **AC-3.3** - Seul groupe
  - Étant donné un seul groupe
  - Quand je saisis sa poignée
  - Alors aucune zone de dépôt n'est proposée

### US-4 - Même fichier dans deux groupes

- **AC-4.1** - Dupliquer
  - Étant donné un onglet dans A
  - Quand je le glisse en tenant Ctrl vers B (barre, bord ou centre)
  - Alors le fichier est aussi ouvert dans B, et reste ouvert dans A
- **AC-4.2** - Document partagé
  - Étant donné le même fichier ouvert dans A et B
  - Quand je tape dans A
  - Alors le texte apparaît aussitôt dans B ; chaque vue garde son propre curseur, sa sélection et son défilement ; Ctrl+Z dans une vue annule les frappes faites **dans cette vue**, une seule fois, et le résultat apparaît dans l'autre (comme l'exemple « split view » de CodeMirror ; natif : une vue `EditorState` de gpui-kit par groupe, modifications recopiées d'une vue à l'autre, `store/buffers.rs`)
- **AC-4.3** - État commun
  - Étant donné le même fichier ouvert dans A et B
  - Quand je le modifie puis l'enregistre depuis B
  - Alors les deux onglets passent « modifié » puis « enregistré » ensemble ; les diagnostics du serveur de langage s'affichent dans les deux vues
- **AC-4.4** - Fermer une seule vue
  - Étant donné le même fichier modifié ouvert dans A et B
  - Quand je ferme son onglet dans A
  - Alors aucune confirmation n'est demandée et les modifications restent dans B ; seule la fermeture de la dernière vue du fichier demande confirmation
- **AC-4.5** - Rechargement depuis le disque
  - Étant donné le même fichier ouvert dans A et B, sans modification
  - Quand il change sur le disque
  - Alors les deux vues montrent le nouveau contenu

### US-5 - Clavier

- **AC-5.1** - Diviser : Ctrl+\ (à droite) ; « Diviser l'éditeur en bas » dans la palette
- **AC-5.2** - Focus : Ctrl+1 … Ctrl+4 donnent le focus au 1er … 4e groupe (ordre de lecture : de gauche à droite, puis de haut en bas) ; un numéro sans groupe ne fait rien
- **AC-5.3** - Déplacer l'onglet : Ctrl+K puis ← → ↑ ↓ déplace l'onglet actif vers le groupe voisin dans cette direction, en créant le groupe s'il n'y en a pas
- **AC-5.4** - Fermer le groupe : Ctrl+K puis W
- **AC-5.5** - Les raccourcis ne cassent aucun raccourci existant de l'éditeur ; ils sont affichés dans la palette

### US-6 - Persistance

- **AC-6.1** - Restauration
  - Étant donné une disposition de trois groupes avec leurs onglets et leurs tailles
  - Quand je relance inser
  - Alors je retrouve les mêmes groupes, tailles, onglets et onglets actifs, et le même groupe actif
- **AC-6.2** - Ancienne session
  - Étant donné une session enregistrée par la version précédente (sans groupes)
  - Quand le workspace est rouvert
  - Alors ses onglets s'ouvrent dans un seul groupe, comme avant
- **AC-6.3** - Dossier indisponible
  - Étant donné un groupe dont tous les onglets viennent d'un dossier hors ligne
  - Quand le workspace est restauré
  - Alors le groupe garde sa place, et ses onglets apparaissent à la reconnexion

### US-7 - Pointeur

- **AC-7.1** - Tout élément cliquable (boutons, onglets d'éditeur et de terminal, lignes de l'explorateur, de la recherche, de Git, des problèmes, récents de l'accueil, options de menu et de la palette, pastilles de la barre d'état) affiche une main au survol
- **AC-7.2** - Les poignées que l'on glisse (`⠿` de groupe, en-têtes de racine de l'explorateur) affichent « grab », et « grabbing » pendant le glisser ; un onglet garde la main au survol et passe à « grabbing » dès que le glisser commence
- **AC-7.3** - Les interstices de redimensionnement gardent leur curseur de redimensionnement ; un élément désactivé n'affiche pas de main

## Hors périmètre

- Détacher un groupe dans une nouvelle fenêtre.
- Glisser des fichiers depuis l'explorateur Windows vers inser.
- Onglets épinglés, aperçu (onglet en italique remplacé au prochain clic).
- Plus de 4 raccourcis de focus (au-delà, à la souris).
- Glisser un onglet de terminal vers l'éditeur.

## Hypothèses

- Le panneau du bas (terminal) reste sous **tout** l'éditeur, quel que soit le découpage.
- Un onglet de diff se comporte comme un onglet de fichier (déplaçable, duplicable).
- « Ctrl+Tab » / « Onglet suivant » parcourent les onglets du groupe actif.
- Les réglages et l'écran d'accueil occupent tout le corps de l'éditeur, par-dessus les groupes, comme aujourd'hui.

## Questions ouvertes

Aucune : les choix ci-dessus ont été tranchés sans interroger l'utilisateur, à sa demande.
