# Spec - Workspace multi-dossiers persisté

- **Slug :** multi-root-workspace
- **Date :** 2026-11-29
- **Statut :** Approuvée (2026-11-29)

## Contexte

Aujourd'hui, inser n'ouvre qu'**un seul dossier racine** à la fois, local ou distant (`crates/inser-editor/src/store/` : `root` + `remote`). Rien de l'état de travail n'est gardé : à la fermeture, on perd le dossier ouvert, les onglets, les dossiers dépliés et la connexion SSH. Seuls les réglages (`localStorage` ; natif : `<data_dir>/settings.json`) et les hôtes SSH récents (`inser.ssh.recents` ; natif : `<data_dir>/ssh-recents.json`) survivent.

Un développeur travaille rarement sur un seul dossier : un front et son API, une lib et l'app qui l'utilise, un dépôt local et le serveur où il tourne. VS Code ou Cursor permettent d'ouvrir plusieurs dossiers dans une même fenêtre (*multi-root workspace*) et de retrouver ce workspace tel quel au relancement. inser doit le faire aussi, en mélangeant dossiers locaux et distants (SSH), sans demander à l'utilisateur de rebâtir son environnement à chaque lancement.

## User stories

- **US-1** - En tant que développeur, je veux **ajouter plusieurs dossiers** (locaux ou distants) à un même workspace, les retirer et les réordonner, pour voir tous mes projets liés dans une seule fenêtre.
- **US-2** - En tant que développeur, je veux qu'inser **enregistre mon workspace** (dossiers et état de l'interface) et **le restaure au lancement**, pour reprendre exactement là où je m'étais arrêté.
- **US-3** - En tant que développeur avec des dossiers distants, je veux que **chaque dossier SSH se reconnecte seul** au lancement et qu'un serveur injoignable **ne bloque pas** les autres dossiers, pour ne pas dépendre de l'état du réseau.
- **US-4** - En tant que développeur, je veux que **l'explorateur, l'ouverture rapide, la recherche, Git, le terminal et les serveurs de langage** fonctionnent sur tous les dossiers du workspace, chacun sur sa propre machine.
- **US-5** - En tant que développeur, je veux **garder plusieurs workspaces nommés** et **basculer** de l'un à l'autre (récents), pour séparer mes contextes de travail.
- **US-6** - En tant que développeur, je veux **exporter un workspace dans un fichier `.inser-workspace`** et **l'importer**, pour le partager, le versionner avec mes projets ou le retrouver sur une autre machine.

## Parcours utilisateur

### Lancement et restauration (US-2, US-3)

```mermaid
flowchart TD
    launch(["Lancement d'inser"]) --> load{"Un workspace a-t-il été ouvert<br/>lors de la dernière session ?"}
    load -- "non (AC-2.3)" --> welcome["Écran d'accueil :<br/>Ouvrir un dossier, workspaces récents"]
    load -- "oui (AC-2.1)" --> mount["Montage de chaque dossier, en parallèle"]
    mount --> kind{"Type du dossier"}
    kind -- "local" --> exists{"Le dossier existe ?"}
    exists -- "oui" --> ok["Dossier monté"]
    exists -- "non (AC-3.4)" --> missing["Dossier grisé « introuvable »<br/>(Retirer / Localiser)"]
    kind -- "SSH" --> conn{"Connexion à l'hôte"}
    conn -- "agent ou clé sans phrase (AC-3.1)" --> ok
    conn -- "secret ou empreinte à saisir (AC-3.2)" --> dialog["Dialogue d'authentification<br/>(un seul par hôte)"]
    dialog -- "validé" --> ok
    dialog -- "annulé" --> offline
    conn -- "injoignable / refusé (AC-3.3)" --> offline["Dossier grisé « hors ligne »<br/>+ bouton Reconnecter"]
    offline -- "Reconnecter (AC-3.5)" --> conn
    ok --> tabs["Onglets du dossier restaurés (AC-2.2)"]
    offline --> pending["Onglets du dossier gardés en attente (AC-2.4)"]
    missing --> pending
```

### Composer le workspace (US-1)

```mermaid
flowchart LR
    ws["Workspace ouvert"] -- "Ajouter un dossier local (AC-1.1)" --> pick["Dialogue système"]
    ws -- "Ajouter un dossier distant (AC-1.2)" --> remote["Vue Remote SSH :<br/>hôte puis dossier"]
    pick --> added["Nouvelle racine dans l'explorateur"]
    remote --> added
    pick -- "déjà présent (AC-1.3)" --> focus["Racine existante mise en évidence"]
    ws -- "Retirer (AC-1.4)" --> confirm{"Onglets modifiés<br/>dans ce dossier ?"}
    confirm -- "non" --> removed["Racine retirée, ses onglets fermés"]
    confirm -- "oui" --> ask["Confirmation"] --> removed
    ws -- "Glisser une racine (AC-1.5)" --> order["Nouvel ordre enregistré"]
```

## Critères d'acceptation

### US-1 - Composer un workspace

- **AC-1.1** - Ajouter un dossier local
  - Étant donné un workspace ouvert avec au moins un dossier
  - Quand j'exécute « Ajouter un dossier au workspace… » et que je choisis un dossier local
  - Alors il apparaît comme une nouvelle racine en bas de l'explorateur, les dossiers déjà ouverts et leurs onglets restent intacts
- **AC-1.2** - Ajouter un dossier distant
  - Étant donné un workspace ouvert
  - Quand je choisis un hôte puis un dossier dans la vue Remote SSH avec l'option « Ajouter au workspace »
  - Alors le dossier distant devient une nouvelle racine, marquée de l'hôte (ex. `vps`), à côté des dossiers locaux
- **AC-1.3** - Doublon
  - Étant donné un dossier déjà présent dans le workspace (même machine, même chemin)
  - Quand je tente de l'ajouter à nouveau
  - Alors aucune racine n'est ajoutée et la racine existante est mise en évidence dans l'explorateur
- **AC-1.4** - Retirer un dossier
  - Étant donné un dossier du workspace
  - Quand je choisis « Retirer du workspace » sur sa racine
  - Alors la racine disparaît, ses onglets, terminaux et serveurs de langage sont fermés, et rien n'est supprimé sur le disque ; si un de ses onglets a des modifications non enregistrées, une confirmation est demandée d'abord
- **AC-1.5** - Réordonner
  - Étant donné un workspace de plusieurs dossiers
  - Quand je glisse une racine au-dessus ou au-dessous d'une autre
  - Alors l'ordre change dans l'explorateur et il est retrouvé au prochain lancement
- **AC-1.6** - Dernier dossier
  - Étant donné un workspace d'un seul dossier
  - Quand je le retire
  - Alors le workspace reste ouvert, vide, et l'explorateur propose « Ajouter un dossier »
- **AC-1.7** - Ouvrir un dossier seul
  - Étant donné n'importe quel état
  - Quand j'utilise « Ouvrir un dossier… » (commande existante)
  - Alors inser ouvre un workspace « sans titre » contenant ce seul dossier (le comportement d'aujourd'hui), lui aussi enregistré et restauré

### US-2 - Enregistrement et restauration

- **AC-2.1** - Restauration au lancement
  - Étant donné que j'ai fermé inser avec un workspace de 3 dossiers ouvert
  - Quand je relance inser
  - Alors le même workspace est rouvert, avec ses 3 dossiers dans le même ordre
- **AC-2.2** - État de l'interface
  - Étant donné qu'avant la fermeture j'avais des onglets ouverts, un onglet actif, des dossiers dépliés, une taille de panneau latéral et le panneau du bas ouvert
  - Quand je relance inser
  - Alors je retrouve les mêmes onglets dans le même ordre, le même onglet actif avec son curseur, les mêmes dossiers dépliés et la même disposition des panneaux
- **AC-2.3** - Premier lancement
  - Étant donné qu'aucun workspace n'a jamais été ouvert (ou que le dernier a été fermé explicitement)
  - Quand je lance inser
  - Alors l'écran d'accueil s'affiche avec « Ouvrir un dossier », « Se connecter à un hôte » et la liste des workspaces récents
- **AC-2.4** - Onglets d'un dossier indisponible
  - Étant donné un dossier hors ligne ou introuvable au lancement
  - Quand le workspace est restauré
  - Alors ses onglets ne sont pas ouverts mais ne sont pas oubliés : ils réapparaissent quand le dossier redevient disponible
- **AC-2.5** - Enregistrement continu
  - Étant donné un workspace ouvert
  - Quand je modifie son contenu ou son état (ajout de dossier, onglet ouvert, dossier déplié…)
  - Alors l'état est enregistré au plus ~1 s après, sans action de ma part ; un arrêt brutal d'inser fait perdre au plus cette dernière seconde
- **AC-2.6** - Fichier disparu
  - Étant donné un onglet enregistré dont le fichier a été supprimé ou renommé entre deux lancements
  - Quand le workspace est restauré
  - Alors cet onglet n'est pas rouvert, sans message d'erreur bloquant
- **AC-2.7** - Base illisible
  - Étant donné une base de données corrompue ou d'une version future
  - Quand je lance inser
  - Alors inser démarre quand même sur l'écran d'accueil, et un message non bloquant indique que les workspaces enregistrés n'ont pas pu être lus ; la base d'origine n'est jamais écrasée sans être d'abord mise de côté
- **AC-2.8** - Aucun secret
  - Étant donné un workspace avec des dossiers SSH dont j'ai saisi le mot de passe ou la phrase de passe
  - Quand j'inspecte la base de données
  - Alors elle ne contient que l'alias, l'utilisateur, l'hôte, le port et le chemin, jamais un mot de passe, une phrase de passe ou une clé
- **AC-2.9** - Terminaux rouverts
  - Étant donné qu'avant la fermeture j'avais deux terminaux ouverts, l'un dans un dossier local, l'autre dans un dossier distant
  - Quand je relance inser
  - Alors deux terminaux neufs (sans l'ancienne sortie) s'ouvrent, chacun dans son dossier et sur sa machine ; celui d'un dossier hors ligne ne s'ouvre qu'à sa reconnexion

### US-3 - Dossiers distants

- **AC-3.1** - Reconnexion silencieuse
  - Étant donné un dossier distant dont l'hôte accepte l'agent SSH ou une clé sans phrase de passe
  - Quand le workspace est restauré
  - Alors le dossier se reconnecte sans aucun dialogue
- **AC-3.2** - Authentification interactive
  - Étant donné deux dossiers sur le même hôte qui demande un mot de passe
  - Quand le workspace est restauré
  - Alors un seul dialogue est montré pour cet hôte, et les deux dossiers se montent une fois le mot de passe validé ; les dossiers locaux et ceux des autres hôtes sont déjà utilisables pendant ce temps
- **AC-3.3** - Hôte injoignable
  - Étant donné un dossier dont l'hôte ne répond pas
  - Quand le workspace est restauré
  - Alors le dossier apparaît grisé « hors ligne » avec un bouton « Reconnecter », et tous les autres dossiers fonctionnent normalement
- **AC-3.4** - Dossier local introuvable
  - Étant donné un dossier local qui n'existe plus (disque débranché, dossier déplacé)
  - Quand le workspace est restauré
  - Alors il apparaît grisé « introuvable » avec « Retirer du workspace » ; il n'est pas retiré automatiquement
- **AC-3.5** - Reconnecter
  - Étant donné un dossier hors ligne
  - Quand je clique « Reconnecter » et que l'hôte répond
  - Alors le dossier se monte et ses onglets en attente sont rouverts
- **AC-3.6** - Connexion partagée
  - Étant donné deux dossiers sur le même hôte (même alias, utilisateur et port)
  - Quand ils sont montés
  - Alors une seule connexion SSH est ouverte pour les deux ; la perte de cette connexion les fait passer tous les deux « hors ligne », sans toucher aux autres dossiers
- **AC-3.7** - Perte en cours de route
  - Étant donné un dossier distant monté avec des onglets modifiés
  - Quand la connexion est perdue
  - Alors le dossier passe « hors ligne » (bandeau existant, limité à ce dossier), ses onglets et modifications sont conservés, et « Reconnecter » le remonte

### US-4 - Fonctions sur tous les dossiers

- **AC-4.1** - Explorateur
  - Étant donné un workspace de plusieurs dossiers
  - Quand j'ouvre l'explorateur
  - Alors chaque dossier est une racine repliable, nommée par son nom de dossier (et son hôte s'il est distant), avec ses actions (actualiser, retirer ; inser n'a pas encore de création de fichier, hors périmètre ici)
- **AC-4.2** - Ouverture rapide
  - Étant donné plusieurs dossiers montés
  - Quand j'utilise « Ouvrir un fichier du dossier… » (Ctrl+P)
  - Alors la liste couvre les fichiers de tous les dossiers montés, chaque résultat indiquant son dossier
- **AC-4.3** - Recherche
  - Étant donné plusieurs dossiers montés, dont un distant
  - Quand je lance « Rechercher dans les fichiers »
  - Alors les résultats viennent de tous les dossiers montés, groupés par dossier ; un dossier hors ligne est signalé comme non cherché
- **AC-4.4** - Git
  - Étant donné plusieurs dossiers qui sont des dépôts Git
  - Quand j'ouvre la vue Git
  - Alors je vois l'état de chaque dépôt séparément, et chaque action (indexer, commit, pull, push) s'applique au dépôt choisi
- **AC-4.5** - Terminal
  - Étant donné plusieurs dossiers
  - Quand j'ouvre un nouveau terminal
  - Alors il s'ouvre dans le dossier du fichier actif (sur sa machine, locale ou distante) ; je peux choisir un autre dossier du workspace
- **AC-4.6** - Serveurs de langage
  - Étant donné un fichier Rust ouvert dans un dossier local et un autre dans un dossier distant
  - Quand je les édite
  - Alors chacun est servi par le serveur de langage de sa propre machine, avec les diagnostics, la complétion et la navigation qui fonctionnent dans les deux
- **AC-4.7** - Onglets de même nom
  - Étant donné deux fichiers `main.rs` ouverts depuis deux dossiers différents
  - Quand je regarde la barre d'onglets
  - Alors chaque onglet indique son dossier pour les distinguer

### US-5 - Plusieurs workspaces

- **AC-5.1** - Nommer
  - Étant donné un workspace « sans titre »
  - Quand je choisis « Enregistrer le workspace sous… » et saisis un nom
  - Alors le workspace porte ce nom (titre de la fenêtre, liste des récents)
- **AC-5.2** - Basculer
  - Étant donné plusieurs workspaces enregistrés
  - Quand j'utilise « Ouvrir un workspace récent… » et en choisis un
  - Alors l'état du workspace courant est enregistré, ses connexions, terminaux et serveurs de langage sont fermés, puis l'autre workspace est restauré comme au lancement (confirmation si des onglets ont des modifications non enregistrées)
- **AC-5.3** - Fermer le workspace
  - Étant donné un workspace ouvert
  - Quand j'exécute « Fermer le workspace »
  - Alors il est enregistré puis fermé, l'écran d'accueil s'affiche, et le prochain lancement s'ouvre sur l'écran d'accueil
- **AC-5.4** - Supprimer un workspace des récents
  - Étant donné la liste des workspaces récents
  - Quand j'en supprime un
  - Alors il disparaît de la liste et de la base ; aucun fichier de projet n'est touché
- **AC-5.5** - Hôtes récents conservés
  - Étant donné des hôtes SSH récents enregistrés par une version précédente d'inser (`localStorage` de l'app Tauri ; natif : `<data_dir>/ssh-recents.json`)
  - Quand je lance la nouvelle version
  - Alors ils apparaissent toujours dans la vue Remote SSH
- **AC-5.6** - Workspaces « sans titre » conservés
  - Étant donné que j'ai ouvert successivement deux dossiers avec « Ouvrir un dossier… »
  - Quand j'ouvre la liste des workspaces récents
  - Alors les deux workspaces « sans titre » y figurent, chacun désigné par ses dossiers (ex. « inser », « api, inser »), et je peux rouvrir l'un ou l'autre avec son état
- **AC-5.7** - Rouvrir le même dossier
  - Étant donné un workspace récent « sans titre » qui contient exactement le dossier `inser`
  - Quand j'utilise « Ouvrir un dossier… » sur `inser`
  - Alors ce workspace existant est rouvert avec son état, au lieu d'en créer un nouveau

### US-6 - Export et import

- **AC-6.1** - Exporter
  - Étant donné un workspace ouvert
  - Quand j'exécute « Exporter le workspace… » et choisis un emplacement
  - Alors un fichier `<nom>.inser-workspace` (JSON lisible) est écrit, contenant le nom du workspace et ses dossiers dans l'ordre (type, chemin, et pour SSH : alias, utilisateur, hôte, port), sans état d'interface et sans aucun secret
- **AC-6.2** - Chemins relatifs
  - Étant donné que j'exporte le fichier dans un dossier parent de certains dossiers locaux du workspace (ex. `Lab\lab.inser-workspace` pour `Lab\inser` et `Lab\api`)
  - Quand le fichier est écrit
  - Alors ces dossiers locaux y sont notés en chemins relatifs au fichier (`inser`, `api`), pour qu'il reste valable une fois copié ailleurs avec les projets ; les autres gardent leur chemin absolu
- **AC-6.3** - Importer
  - Étant donné un fichier `.inser-workspace` valide
  - Quand j'exécute « Ouvrir un fichier de workspace… » et le choisis
  - Alors un nouveau workspace est créé avec ce nom et ces dossiers, puis ouvert comme au lancement (dossiers montés en parallèle, introuvables ou hors ligne grisés)
- **AC-6.4** - Réimporter le même fichier
  - Étant donné un fichier déjà importé
  - Quand je l'importe à nouveau
  - Alors le workspace issu de ce fichier est rouvert avec son état, ses dossiers mis à jour d'après le fichier, sans créer de doublon
- **AC-6.5** - Fichier invalide
  - Étant donné un fichier qui n'est pas du JSON, n'a pas le bon format ou vient d'une version future
  - Quand je l'importe
  - Alors un message non bloquant explique le problème, et le workspace courant reste ouvert, inchangé

## Hors périmètre

- Plusieurs fenêtres (une fenêtre = un workspace, comme aujourd'hui).
- Garder les modifications non enregistrées entre deux lancements (*hot exit*) : la fermeture demande toujours confirmation, comme aujourd'hui.
- Restaurer le contenu ou l'historique des terminaux.
- Réglages propres à un workspace ou à un dossier (les réglages restent globaux).
- Synchronisation des workspaces entre machines ou dans le cloud.
- Mémoriser un mot de passe ou une phrase de passe SSH.
- Séparation de l'éditeur en colonnes.

## Hypothèses

- « Ouvrir un dossier… » garde son rôle actuel : il **remplace** le workspace ouvert ; l'ajout passe par une commande dédiée.
- Pas de limite au nombre de dossiers par workspace ; l'usage visé est de 1 à ~10.
- La base de données vit dans le dossier de données de l'application (`%APPDATA%\dev.inser.app` sous Windows, d'après l'identifiant Tauri, repris tel quel par inser natif ; `INSER_DATA_DIR` le remplace), pas dans les projets.
- Le fichier `.inser-workspace` est une **source d'import**, pas un fichier lié : modifier le workspace dans inser ne réécrit pas le fichier ; il faut l'exporter à nouveau.

## Décisions (Gate 1, 2026-11-29)

- **Export / import `.inser-workspace`** : dans cette version (US-6).
- **Terminaux** : rouverts au lancement comme **nouveaux shells** dans le même dossier (sans leur sortie), seulement pour les dossiers montés ; ceux d'un dossier hors ligne s'ouvrent à sa reconnexion.
- **Workspaces « sans titre »** : tous gardés dans les récents (AC-5.6), un même jeu de dossiers rouvrant le workspace existant (AC-5.7).

## Questions ouvertes

Aucune.
