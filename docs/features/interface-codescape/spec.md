# Spec - Mode Agents à l'interface de Codescape

> **Nom du harness.** Document écrit quand le harness s'appelait termorcharness (RPC 1 et 2) : ces mentions sont historiques. Le harness actuel est orcharness (`makescape/orcharness`, daemon `orcharness-kerneld`, RPC 4) ; la page Application montre aujourd'hui le Kernel épinglé ou le paquet installé. Voir le [README](../../../README.md#orcharness-en-développement).

- **Slug :** interface-codescape
- **Date :** 2026-11-30
- **Statut :** Approuvée le 2026-11-30 (lot 1 d'abord)
- **Référence :** `makescape/codescape` (application macOS Rust / GPUI, elle-même portage d'« escape »), lue au dépôt le 2026-11-30, sans exécution ni capture d'écran

## Contexte

Le mode Agents d'inser a le squelette de Codescape (barre latérale, fil, compositeur, approbations, diff, réglages), mais plusieurs commandes sont factices (Rechercher, Automatisations, Artefacts, Usage, cloche, sessions archivées, pièces jointes, Terminal, Aperçu) et l'outillage autour de la session manque. L'utilisateur veut **toute l'interface de Codescape**.

Les deux applications parlent au même harness. Les méthodes qui manquent au client d'inser (activité, journal, suppression, checkpoints, application et publication des changements, lecture de fichiers…) existent dans le dépôt `termorcharness` local ; la version du daemon installé sera vérifiée lot par lot.

## User stories

- **US-1** - En tant que développeur, je veux **la même disposition que Codescape** (barre de titre, liste des sessions, fil, colonne de droite), pour passer d'une application à l'autre sans réapprendre.
- **US-2** - En tant que développeur, je veux **ranger mes sessions** (chercher, filtrer, renommer, archiver, supprimer), pour m'y retrouver quand elles s'accumulent.
- **US-3** - En tant que développeur, je veux **écrire à l'agent sans attendre** (pièces jointes, brouillons, file d'attente), pour ne rien perdre pendant un tour.
- **US-4** - En tant que développeur, je veux **relire et livrer le travail** (fichiers, diff, terminal, checkpoints, publication), sans quitter la fenêtre.
- **US-5** - En tant que développeur, je veux **suivre mon usage et régler le harness** depuis les mêmes écrans que Codescape.

## Parcours

```mermaid
flowchart TD
    start(["Mode Agents"]) --> harness{"Harness prêt ?"}
    harness -- "non (AC-1.5)" --> badge["Badge d'état dans la barre de titre"]
    harness -- "oui" --> list["Liste des sessions (AC-1.2)"]
    list -- "chercher, filtrer, Ctrl+K (AC-2.1)" --> pick["Session choisie ou nouvelle"]
    pick --> thread["Fil et compositeur"]
    thread -- "envoi pendant un tour (AC-3.2)" --> queue["Message en file"]
    queue -- "tour en échec ou arrêté (AC-3.3)" --> held["File suspendue, « Reprendre »"]
    queue -- "tour fini" --> thread
    thread -- "colonne de droite (AC-4.1)" --> review["Fichiers, diff, terminal"]
    review -- "appliquer, publier (AC-4.3)" --> ok{"Accepté par le harness ?"}
    ok -- "oui" --> done["Changements livrés"]
    ok -- "non (AC-4.5)" --> err["Refus affiché tel quel, « Réessayer »"]
    list -- "jauge ou réglages (AC-5.1)" --> settings["Forfait et usage, réglages"]
```

## Lots et critères d'acceptation

Chaque lot est livrable seul, avec sa propre conception (gate 2) avant le code.

### Lot 1 - Châssis (US-1)

- **AC-1.1** - La barre de titre montre le logo du moteur et le titre de la session, les bascules de la barre latérale et de la colonne de droite. (Le bouton Approbations, d'abord prévu ici, a été retiré le 2026-11-30 à la demande de l'utilisateur.)
- **AC-1.2** - La barre latérale est une liste plate de sessions en cartes à deux lignes (projet et état ou âge ; titre et moteur), la plus récemment active d'abord.
- **AC-1.3** - Un compteur par compte d'abonnement connecté (anneau autour du logo, pourcentage de la fenêtre la plus consommée, ambre dès 75 %, rouge dès 90 %, « — » si inconnu) est au pied de la barre latérale, à gauche des Réglages (d'abord prévu dans la barre de titre, déplacé le 2026-11-30 à la demande de l'utilisateur) ; il remplace l'ancienne jauge unique ; un clic ouvre l'usage de ce compte.
- **AC-1.4** - La barre latérale (224 à 360 px) et la colonne de droite (320 à 960 px) se redimensionnent, et leur largeur est retrouvée au lancement.
- **AC-1.5** - Un harness absent ou arrêté se voit dans la barre de titre ; aucun compteur n'affiche alors de valeur.
- **AC-1.6** - Les notifications s'empilent (trois au plus) avec leur ton, leur durée et leur action.

### Lot 2 - Sessions (US-2)

- **AC-2.1** - La recherche, le filtre par projet et la palette Ctrl+K trouvent une session sans tenir compte des accents ni de la casse ; la palette met d'abord celles qui attendent une décision.
- **AC-2.2** - Le menu d'une session permet d'ouvrir, renommer (F2), copier l'identifiant ou le chemin, archiver et supprimer ; la sélection multiple agit sur toutes.
- **AC-2.3** - Archiver propose « Annuler » ; la page Archivées permet de chercher, rouvrir, restaurer.
- **AC-2.4** - Supprimer passe par un dialogue qui dit ce qui part et ce qui reste ; un projet exige de taper son nom ; un échec laisse relancer le reste.
- **AC-2.5** - « Ajouter un projet » permet de parcourir un dossier, cloner une URL ou créer un projet.
- **AC-2.6** - Titres et archives survivent au redémarrage.

### Lot 3 - Conversation et compositeur (US-3)

- **AC-3.1** - On joint des fichiers par le menu, le glisser-déposer ou le collage ; une erreur de lecture est dite.
- **AC-3.2** - Envoyer pendant un tour met le message en file ; on peut le monter, le modifier, l'envoyer tout de suite ou le supprimer ; un envoi par tour.
- **AC-3.3** - Un arrêt ou un échec suspend la file ; rien n'est envoyé deux fois, y compris après un redémarrage.
- **AC-3.4** - Brouillons gardés par session ; mentions `@` d'une session et commandes `/`.
- **AC-3.5** - Recherche dans le fil (Ctrl+F), saut de tour en tour, résumé des changements sous le dernier tour, long fil fluide.
- **AC-3.6** - L'écran « nouvelle session » occupe la colonne (annonce de ce que fera l'envoi ; le projet, ou « Sans projet », se choisit dans la puce du projet - la liste « Projets récents » a été retirée le 2026-11-30) ; la confiance projet et l'usage du contexte s'affichent près du compositeur.

### Lot 4 - Revue et livraison (US-4)

- **AC-4.1** - La colonne de droite est à onglets (Fichiers, Changements, Terminaux, Chat latéral, Nouvel onglet).
- **AC-4.2** - Explorateur de la tâche, aperçu de fichier numéroté, liens `fichier:ligne` du fil, diff coloré, terminal dans le dossier de la session.
- **AC-4.3** - Appliquer au projet, restaurer ou bifurquer depuis un checkpoint, publier et rebaser, avec confirmation avant toute écriture.
- **AC-4.4** - Le panneau de session montre branche, changements, serveurs locaux, usage, pull request et éditeur.
- **AC-4.5** - Un refus du harness est affiché tel quel, avec « Réessayer » ; rien n'est annoncé réussi sans sa réponse.

### Lot 5 - Écrans et réglages (US-5)

- **AC-5.1** - « Forfait et usage » : un onglet par compte, les fenêtres de quota, puis l'activité (chiffres, calendrier de 53 semaines, tokens sur 30 jours, tours par heure), historiques locaux de Codex et Claude Code compris, sans double compte.
- **AC-5.2** - Pages Approbations, Activité, Suivi des sessions, Journal.
- **AC-5.3** - Pages Application, Développement (noyaux), modèles visibles, OpenCode ; filtre dans la navigation des réglages. (Pas de page Extensions : inser ne gère qu'un paquet termorcharness signé, son état est dans « Application » ; décidé le 2026-11-30.)
- **AC-5.4** - Apparence : thèmes Clair, Sombre et Bordeaux, accent, taille du texte, densité.

## Hors périmètre

- Reprendre le code Rust / GPUI : l'interface est refaite en React. *(Note : inser natif a depuis porté cette interface React en GPUI, à l'identique.)*
- Le mode Editor, inchangé (hormis les thèmes du lot 5).
- Harness distant par SSH, section « Bots » (alpha).
- Carte d'objectif `/goal`, inspecteur de mission et sous-agents (à reprendre après le lot 5).
- La fidélité au pixel près tant que Codescape n'a pas été vu à l'écran.

## Hypothèses

- « Toute l'interface » vise le **mode Agents**.
- Les **volets divisés** d'inser, absents de Codescape, sont **conservés**.
- Les thèmes de Codescape s'appliquent à toute la fenêtre, mode Editor compris (la barre de titre est commune ; décidé le 2026-11-30) ; `DESIGN.md` est mis à jour au lot 5.
- Cmd devient Ctrl ; les conflits avec l'éditeur et avec AltGr sont réglés en conception.
- Interface en français.

## Questions ouvertes

- [x] Ordre des lots : 1 à 5, lot 1 d'abord.
- [x] Volets divisés : conservés (hypothèse retenue).
- [x] Thème par défaut : le graphite d'inser et son accent ambre (2026-11-30).
- [ ] Pas de capture de Codescape : le visuel du lot 1 vient de la lecture des sources.
