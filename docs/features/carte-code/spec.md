# Spec - Carte du code (vue 3D façon codescape)

- **Slug :** carte-code
- **Date :** 2026-11-30
- **Statut :** Abandonnée : écrite à partir du mauvais dépôt (`flop-labs/codescape`). La référence voulue est `makescape/codescape`, une application d'agents de code. Ne pas implémenter.

## Contexte

inser montre un dépôt sous forme d'arbre et d'onglets : on ne voit jamais l'ensemble du code, ni où tombent les changements en cours. L'utilisateur demande « une interface comme codescape » : [flop-labs/codescape](https://github.com/flop-labs/codescape), une carte 3D d'un dépôt Git que l'on survole, inspirée du visualiseur « Makepad Scope » de Rik Arends.

Ce qui en est repris :

- chaque **dossier** est un bloc en relief, les sous-dossiers empilés sur leur parent ;
- chaque **fichier** est une tuile plate qui porte son vrai texte, en colonnes pour rester à peu près carrée ;
- **deux niveaux de détail** : de loin une miniature colorée par la syntaxe, de près le texte net ;
- les **changements Git** marqués sur la carte.

codescape est une application Rust / Makepad autonome : on n'en reprend pas le code, on refait cette interface dans inser.

## User stories

- **US-1** - En tant que développeur, je veux **voir tout mon dépôt d'un coup** en une carte 3D, pour en saisir la taille et la forme.
- **US-2** - En tant que développeur, je veux **voler dans la carte** à la souris et au clavier, jusqu'à lire un fichier.
- **US-3** - En tant que développeur, je veux **ouvrir dans l'éditeur** le fichier (et la ligne) que je regarde.
- **US-4** - En tant que développeur, je veux **voir mes changements Git sur la carte**, pour repérer ce que touche mon travail.

## Parcours

```mermaid
flowchart TD
    cmd(["Commande « Carte du code »"]) --> folder{"Un dossier local est ouvert ?"}
    folder -- "non (AC-1.4)" --> empty["Message et bouton « Ouvrir un dossier »"]
    folder -- "distant (AC-1.5)" --> remote["« Pas encore disponible sur une machine distante »"]
    folder -- "oui" --> gl{"Rendu 3D disponible ?"}
    gl -- "non (AC-1.6)" --> nogl["Message ; l'éditeur reste utilisable"]
    gl -- "oui" --> load["Lecture des fichiers, progression (AC-1.2)"]
    load --> map["Vue d'ensemble (AC-1.1)"]
    map -- "glisser, molette, clavier (AC-2.1)" --> fly["Déplacement dans la carte"]
    fly -- "de près (AC-2.3)" --> reading["Texte net"]
    map -- "clic sur un fichier (AC-2.2)" --> reading
    reading -- "double-clic ou Entrée (AC-3.1)" --> editor["Fichier ouvert à la ligne visée"]
    map -- "dépôt Git modifié (AC-4.1)" --> diff["Marques et liste des changements"]
    map -- "Échap (AC-3.2)" --> back["Retour à l'éditeur"]
```

## Critères d'acceptation

### US-1 - La carte

- **AC-1.1** - Vue d'ensemble
  - Étant donné un dossier local ouvert
  - Quand je lance « Carte du code » (palette ou bouton)
  - Alors la zone de travail montre la carte en vue d'ensemble : dossiers en blocs empilés et nommés, une couleur par dossier de premier niveau, fichiers en tuiles, avec le nombre de fichiers et de lignes
- **AC-1.2** - Chargement
  - Étant donné un gros dépôt (environ 5 000 fichiers, 1 million de lignes)
  - Quand la carte se charge
  - Alors une progression s'affiche, l'interface reste réactive, et la carte est visible en moins de 5 s sur la machine de développement
- **AC-1.3** - Fichiers écartés
  - Étant donné des fichiers ignorés par Git, binaires, verrous de dépendances, minifiés ou de plus de 20 000 lignes
  - Quand la carte se construit
  - Alors ils n'ont pas de tuile, et la carte dit combien de fichiers ont été écartés
- **AC-1.4** - Aucun dossier : la vue propose d'en ouvrir un.
- **AC-1.5** - Dossier distant : la vue dit que la carte n'est pas encore disponible en SSH.
- **AC-1.6** - Pas de rendu 3D (ou contexte graphique perdu) : message clair, l'éditeur reste intact.
- **AC-1.7** - Plusieurs dossiers : je choisis celui que montre la carte ; par défaut celui du fichier actif.

### US-2 - Voler

- **AC-2.1** - Commandes
  - Étant donné la carte affichée
  - Quand je glisse, glisse au clic droit (ou avec Maj), tourne la molette ou utilise le clavier (flèches ou ZQSD selon la disposition, `H` pour la vue d'ensemble)
  - Alors la caméra se déplace, pivote, ou zoome vers le pointeur ; `H` revient à la vue d'ensemble
- **AC-2.2** - Aller à un fichier : un clic sur une tuile fait voler la caméra jusqu'à une distance de lecture ; le survol montre son chemin.
- **AC-2.3** - Deux niveaux de détail : de près, le texte réel est net à tout zoom ; de loin, la miniature garde les couleurs de syntaxe sans scintiller.
- **AC-2.4** - Fluidité : 60 images par seconde visées en déplacement sur le dépôt d'inser ; à l'arrêt, la carte ne consomme pas de rendu continu.
- **AC-2.5** - Mouvement réduit : si le système le demande, les vols sont remplacés par un saut direct.

### US-3 - Revenir au code

- **AC-3.1** - Double-clic sur une ligne (ou Entrée sur le fichier visé) : l'éditeur ouvre ce fichier à cette ligne.
- **AC-3.2** - Échap ou le bouton de fermeture revient à l'éditeur tel qu'il était ; rouvrir la carte retrouve la même position de caméra.

### US-4 - Changements Git

- **AC-4.1** - Marques : les fichiers modifiés, ajoutés et supprimés par rapport à `HEAD` se distinguent sur la carte (lignes marquées de près, tuile teintée de loin).
- **AC-4.2** - Liste : un panneau liste les fichiers changés avec leurs `+` / `−`, y compris les supprimés (sans tuile) ; un clic y fait voler la caméra.
- **AC-4.3** - Fraîcheur : un fichier modifié sur le disque met à jour sa tuile et ses marques sans recharger toute la carte.
- **AC-4.4** - Hors dépôt Git : la carte fonctionne, sans marques, et le dit.

## Hors périmètre (v1)

- Dépôts distants (SSH).
- Modifier du code sur la carte.
- Visite guidée, enregistrement vidéo, traces Quint, comparaison de révisions ou de pull requests.
- Activité des agents affichée sur la carte (suite possible).
- Un affichage équivalent pour lecteur d'écran : l'explorateur reste le chemin accessible.

## Hypothèses

- La carte est une **vue du mode Editor**, plein cadre, ouverte à la demande ; elle ne remplace ni l'explorateur ni les onglets.
- « Comme codescape » veut dire **en 3D**, avec la même grammaire visuelle, aux couleurs d'inser (`DESIGN.md`).
- La liste des fichiers vient de la même source que l'ouverture rapide (`fs_list_files`).

## Questions ouvertes

- [ ] La carte doit-elle vivre dans le mode Editor (hypothèse) ou dans le mode Agents ?
- [ ] La v1 limitée aux dossiers locaux convient-elle ?
