# inser

Éditeur de code de bureau, léger et rapide, en Rust de bout en bout avec GPUI (gpui-kit 0.12), éditeur de code de gpui-kit (tree-sitter) et terminal `alacritty_terminal`, sans webview ni JavaScript. L’interface démarre en anglais et propose le français dans les réglages d’apparence.

> **inser natif.** Périmètre de l'app d'origine (`../inser`, Tauri 2 + React 19 + CodeMirror 6), repris tel quel : le portage vise le même produit, écran pour écran. Seuls les détails techniques propres à l'ancienne pile ont été remplacés.

## Utilisateurs

Développeurs qui veulent un éditeur sobre pour ouvrir un dossier, parcourir ses fichiers et les modifier, en local puis sur des machines distantes, sans la lourdeur d'un IDE complet.

## Tâche principale

Ouvrir un dossier, trouver un fichier, l'éditer, l'enregistrer. L'interface s'efface derrière le code.

## Feuille de route

1. Coquille et éditeur local : explorateur, onglets, édition, enregistrement. **Fait.**
2. Palette de commandes, ouverture rapide, recherche dans le projet. **Fait.**
3. Terminal intégré, Git (statut, indexation, commit, pull/push, diff) et rafraîchissement en direct depuis le disque. **Fait.**
4. Remote SSH : workspace sur une machine distante. **Fait.**
5. LSP : complétion, diagnostics, navigation. **Fait.**
6. Workspace multi-dossiers persisté : plusieurs dossiers locaux et distants dans une fenêtre, enregistrés et restaurés au lancement. **Fait.**
7. Groupes d'éditeurs : plusieurs fichiers côte à côte ou empilés, composés par glisser-déposer. **Fait.**

La feuille de route ci-dessus concerne le mode Editor. Les sessions d’agents ont leur propre
mode, accessible depuis la barre de titre.

## Enregistrer et publier dans Editor

L’enregistrement compare les octets du fichier avec la version ouverte ou enregistrée,
fins de ligne comprises. Si le fichier a changé, **Comparer** montre un instantané en
lecture seule. **Recharger depuis le disque** remplace les modifications de l’éditeur.
**Garder ma version** conserve le texte saisi. Il faut ensuite enregistrer et le contrôle
est refait si la cible a encore changé. Après une reconnexion, vérifier la cible avant
de reprendre le travail.

Dans Git, la confirmation d’un abandon est liée à la machine, au dépôt et aux fichiers
relus. Un changement de cible ou de contenu oblige à recommencer. Pour publier une
branche sans amont, choisir explicitement un distant. En cas de configuration ambiguë,
vérifier les destinations dans le terminal.

## Mode Agents

L’utilisateur choisit une consigne, un projet éventuel, un moteur et un niveau d’autorisation.
Il peut suivre plusieurs tâches, ouvrir directement une demande en attente, répondre dans le
fil et relire le résultat dans la colonne de droite. Un commentaire de diff prépare un brouillon
que l’utilisateur peut relire avant l’envoi.

Sur un profil neuf Mac avec puce Apple, le premier démarrage d’Agents installe le Kernel
Orcharness. Le mode Auto peut écrire des fichiers ordinaires sans accord supplémentaire.
Après un refus de quota, l’envoi proposé à un autre compte demande une confirmation.
Si la livraison d’un message reste incertaine, vérifier le fil avant de reprendre la file.
Voir le [guide de démarrage](GETTING_STARTED.md) pour le choix du moteur et les données locales.

La liste des sessions, le Board et la palette donnent accès aux mêmes tâches. Les conversations
annexes restent rattachées à leur session. Les objectifs, les travailleurs, les opérations sur les
plans et les pages de réglages dépendent des capacités du harness et du moteur.

Le Kernel peut fournir un dossier de session sans projet. Bash demande un dossier Linux
explicite et une consigne texte. Les actions locales sur les fichiers ne sont proposées que
lorsque le chemin de la session peut être utilisé sur la machine d’Inser. Voir les
[limites du transport Bash](docs/reference.fr.md#cas-du-daemon-bash).

Les critères de référence figurent dans [Interface Codescape](docs/features/interface-codescape/spec.md)
et [Objectifs et sous-agents](docs/features/objectifs-sous-agents/spec.md).

## Remote SSH (v1)

Ouvrir un dossier d'une machine distante par SSH ; explorateur, ouverture et enregistrement, ouverture rapide, recherche, terminal, Git et rafraîchissement en direct fonctionnent comme en local. Rien n'est installé sur le serveur.

- Une connexion par machine (même alias, utilisateur et port), partagée par tous les dossiers du workspace sur cet hôte (russh, pur Rust), multiplexée : SFTP pour les fichiers, un canal par commande, un par terminal ; keep-alive toutes les 15 s, perte signalée après ~45 s sans réponse.
- Hôtes : `~/.ssh/config` (Host, HostName, User, Port, IdentityFile, IdentitiesOnly, Include), saisie `utilisateur@hôte:port`, récents (sans secret).
- Clés d'hôte vérifiées contre `~/.ssh/known_hosts` (noms en clair, jokers, `[hôte]:port`, entrées hachées `|1|`, `@revoked`) : inconnue → empreinte SHA256 à approuver puis ajout au fichier ; différente → refus, sans contournement.
- Authentification : agent SSH (tube nommé OpenSSH sous Windows), fichiers de clé (phrase de passe demandée si chiffrée), puis mot de passe (ou clavier interactif). Secrets saisis dans un dialogue masqué, jamais journalisés ni écrits, effacés après usage ; pas de « mémoriser le mot de passe ».
- Liste et recherche par `rg` s'il est présent sur le serveur, sinon `git ls-files`/`find` et `grep` ; surveillance par relevés `find` comparés (empreinte `cksum` à chaque tour, relevé complet seulement si elle change, intervalle de 2 à 30 s selon le coût).
- Connexion perdue : les dossiers de cette machine passent « hors ligne » sans toucher aux autres ; bandeau non bloquant, onglets et modifications conservés, « Reconnecter » remonte ces dossiers.

Limites v1 :
- Le remplacement d’un fichier distant exige un renommage atomique pris en charge par le serveur SFTP. Les liens physiques, ACL et attributs étendus ne sont pas tous représentés en SFTP v3.
- Non pris en charge : ProxyJump, ProxyCommand, HostKeyAlias, LocalCommand (connexion refusée, jamais tentée en direct), blocs `Match`, certificats (hôte ou utilisateur), redirection d'agent ou de ports, X11, GSSAPI.
- Shell de connexion compatible POSIX requis (sh, bash, zsh, dash, ksh) ; fish ou csh non pris en charge.
- Sans `rg` : la regex passe par `grep -E` (dialecte POSIX), les lignes sont revérifiées par le moteur local ; GNU ou BSD grep requis. Sans GNU find (macOS, BSD) : la surveillance ne voit que créations et suppressions (les fichiers ouverts sont revérifiés au retour dans la fenêtre).
- Au plus 4 commandes simultanées par connexion (OpenSSH limite à 10 canaux, SFTP et terminaux compris), partagées entre tous les dossiers d'un même hôte (Git, surveillance, recherche).
- Annuler une commande envoie SIGKILL au programme distant (si le serveur relaie les signaux) puis ferme le canal.

## Langages (LSP, v1)

Serveurs de langage lancés sur la machine du dossier (en local, ou sur la machine distante au travers de la connexion SSH), jamais installés par inser. Un serveur par famille et par dossier du workspace, démarré à l'ouverture du premier fichier concerné, arrêté au retrait du dossier, à son passage hors ligne, au changement de workspace, à la fermeture de la fenêtre et 60 s après la fermeture du dernier fichier ; relancé après une reconnexion SSH.

- Serveurs cherchés dans le PATH de la machine du workspace, le premier trouvé l'emportant : `rust-analyzer` (Rust), `typescript-language-server --stdio` (TS/JS/TSX/JSX), `pyright-langserver --stdio` puis `pylsp` (Python), `gopls` (Go), `clangd` (C/C++), `vscode-json-language-server`, `vscode-css-language-server`, `vscode-html-language-server` (`--stdio`), `yaml-language-server --stdio` (YAML), `taplo lsp stdio` (TOML), `bash-language-server start` (sh, bash, zsh, `.bashrc`, `.zshrc`…), `marksman server` (Markdown), `docker-langserver --stdio` (`Dockerfile`, `Containerfile`, `*.dockerfile`), `lua-language-server` (Lua), `intelephense --stdio` (PHP).
- Recherche : en local, le PATH (sous Windows avec PATHEXT, donc les `.cmd` de npm). À distance, `command -v`, puis un shell de connexion (`-l`, PATH des profils, ex. `~/.cargo/bin`), puis un shell interactif (`-i`, `~/.bashrc` / `~/.zshrc`, là où nvm, fnm, asdf ou pyenv complètent le PATH), borné à 10 s par `timeout` s'il existe (20 s pour toute la recherche) ; ces deux shells sont celui de l'utilisateur s'il est compatible POSIX, sinon `bash`, et leurs bannières ou avertissements sont ignorés. Un serveur trouvé par l'un de ces shells est lancé par son chemin absolu, son dossier en tête du PATH, pour que ses voisins suivent (`node` pour un serveur npm sous nvm, `cargo` pour rust-analyzer).
- Serveur absent : pas de fenêtre, une mention discrète dans la barre d'état (« rust-analyzer absent ») dont l'info-bulle nomme le programme à installer.
- Réglages, section « Langages » : pour chaque famille, le serveur trouvé et son chemin sur la machine du workspace (locale ou distante), ou « absent » avec les programmes cherchés, dans l'ordre. Toutes les familles sont cherchées en même temps, sans lancer aucun serveur, chaque recherche bornée à 30 s (une recherche trop longue compte comme absente).
- Arrêt inattendu : relance automatique, au plus 3 fois en 3 minutes (0,5 s, 2 s, 5 s), puis « arrêté » dans la barre d'état avec la fin de sa sortie d'erreur ; un clic (ou « Redémarrer le serveur de langage ») le relance.
- Synchronisation : `didOpen` / `didChange` incrémental (modifications regroupées 120 ms, envoyées tout de suite avant une requête) / `didSave` / `didClose`, versionnés, rechargements depuis le disque compris. Positions UTF-16 des deux côtés ; URI `file:///C:/…` (UNC `file://serveur/…`) en local Windows, `file:///home/…` à distance.
- Diagnostics : vagues et pastilles de gouttière, onglet « Problèmes » du panneau du bas (Ctrl+Maj+M), compteurs erreurs / avertissements dans la barre d'état.
- Complétion (caractères déclencheurs, `textEdit`, éditions annexes comme les imports, snippets avec points d'arrêt, documentation à la demande), survol (Markdown rendu sans HTML), aide à la signature, aller à la définition (F12, Ctrl+clic), toutes les références (Maj+F12, onglet « Références »), renommage (F2, fichiers ouverts annulables, fichiers fermés réécrits par le backend), mise en forme du document (Maj+Alt+F).

Limites v1 :
- Un seul niveau de configuration : pas de réglages par serveur (`workspace/configuration` répond vide), pas de `initializationOptions`.
- Renommages et actions de code dépendent du serveur. Un lot qui touche plusieurs documents exige qu’ils soient tous ouverts et que leurs versions puissent être vérifiées. Un fichier fermé ne peut être modifié que seul, après relecture. Créer, renommer ou supprimer un fichier par une action LSP est refusé.
- Pas de symboles du document ou du workspace, de coloration sémantique, d’indices en ligne, de mise en forme d’une sélection ni de diagnostics « pull ».
- Plusieurs définitions : listées dans « Références », pas d'aperçu en ligne (« peek »).
- Dans un fichier servi par un serveur, Ctrl+clic va à la définition au lieu d'ajouter un curseur.
- À distance, un serveur trouvé seulement par un shell de connexion ou interactif ne reçoit que son propre dossier en plus du PATH des commandes non interactives, pas le reste de l'environnement de ce shell (variables de nvm, de pyenv…). Un outil chargé à la demande par une fonction du shell (nvm « paresseux ») n'est pas trouvé.
- Pas de réglage pour choisir un autre programme ou un chemin explicite par famille.

## Workspaces (v1)

Un workspace réunit plusieurs dossiers, locaux ou distants (SSH), dans une même fenêtre. Il est enregistré en continu et rouvert tel quel au lancement.

- Explorateur à une racine par dossier : ajouter (local ou distant), retirer, réordonner par glisser-déposer ou Alt+↑/↓. Un dossier est « hors ligne » (hôte injoignable, bouton Reconnecter) ou « introuvable » (Localiser…, Retirer) sans bloquer les autres.
- Ouverture rapide, recherche, Git (un dépôt choisi parmi ceux de tous les dossiers), terminal (dans le dossier du fichier actif, ou au choix) et serveurs de langage couvrent tous les dossiers montés, chacun sur sa machine.
- Enregistré dans une base SQLite du dossier de données de l'application (`%APPDATA%\dev.inser.app\inser.db`, la même base que l'app d'origine ; `INSER_DATA_DIR` désigne un autre dossier) : dossiers, onglets et curseurs, dossiers dépliés, disposition des panneaux, terminaux (rouverts comme nouveaux shells). Écriture au plus ~1 s après un changement, et à la fermeture. Aucun secret enregistré.
- Au lancement : dernier workspace rouvert, dossiers montés en parallèle, un seul dialogue d'authentification à la fois par hôte ; onglets d'un dossier indisponible gardés en attente. Base illisible ou d'une version future : mise de côté (`inser.db.broken-…`), jamais écrasée.
- Workspaces nommés (« Enregistrer le workspace sous… ») ou sans titre, tous gardés dans les récents de l'écran d'accueil ; « Ouvrir un dossier… » rouvre le workspace sans titre qui contient exactement ce dossier.
- Export / import d'un fichier `.inser-workspace` (JSON : nom et dossiers, chemins relatifs au fichier quand c'est possible, sans état d'interface ni secret). Un chemin réseau (UNC) est refusé à l'import.

Limites v1 : une fenêtre = un workspace ; pas de conservation des modifications non enregistrées entre deux lancements ; pas de réglages par workspace ; le fichier `.inser-workspace` est une source d'import, pas un fichier lié ; pas de création de fichier depuis l'explorateur.

## Groupes d'éditeurs (v1)

Le corps de l'éditeur se divise en groupes, côte à côte ou empilés, chacun avec ses onglets dans son en-tête (poignée ⠿, onglets, × du groupe ; fil d'Ariane en dessous). La barre de titre ne porte plus d'onglets.

- Diviser : Ctrl+\ (à droite), « Diviser l'éditeur en bas » dans la palette ; un fichier s'ouvre dans le groupe actif.
- Glisser un onglet vers la barre d'un groupe (position), vers un bord (nouveau groupe) ou vers le centre ; Ctrl pour l'ouvrir aussi dans la cible. Glisser la poignée ⠿ déplace le groupe (bord) ou le fusionne (centre). Un fichier de l'explorateur se dépose de la même façon. Échap annule ; zones et aperçu affichés pendant le glisser.
- Le même fichier dans deux groupes partage son texte, son état « modifié » et ses diagnostics ; chaque vue garde son curseur, son défilement et son historique d'annulation. Seule la fermeture de la dernière vue d'un fichier modifié demande confirmation.
- Clavier : Ctrl+1…4 (groupe), Ctrl+K puis flèche (déplacer l'onglet), Ctrl+K W (fermer le groupe). Les raccourcis suivent la touche physique (AZERTY compris).
- Groupes redimensionnables (minimum 240 × 120 px), disposition enregistrée dans la session du workspace.

Limites v1 : pas de détachement dans une autre fenêtre ; pas de glisser depuis l'explorateur Windows ; raccourcis de focus limités aux 4 premiers groupes.

## Makefile et aperçu Markdown (v1)

- `Makefile`, `makefile`, `GNUmakefile`, `Makefile.<suffixe>` et `*.mk` sont colorés (cibles, variables, directives, fonctions, recettes) et toujours indentés par des tabulations, quel que soit le réglage.
- Un fichier Markdown s'ouvre en aperçu dans un onglet : Ctrl+Maj+V (même groupe), Ctrl+K V ou le bouton de l'en-tête (à droite). Il suit la saisie sans enregistrement et revient à la réouverture du workspace.
- L'aperçu n'exécute et ne charge rien : le HTML s'affiche comme du texte, une image est remplacée par son texte alternatif et son chemin, un lien web est copié, un lien vers un fichier du dossier l'ouvre.

Limites v1 : pas d'images, de Mermaid ni de formules ; pas de défilement synchronisé avec la source ; sur une machine distante, un changement fait hors d'inser peut mettre jusqu'à 30 s à apparaître.

## Limites de la v1 dans son ensemble

- Une seule fenêtre.
- Réglages limités (icônes, éditeur, terminal, état des serveurs de langage) ; pas de thème clair, pas d'extensions.
- Pas de débogueur, pas de tâches, pas d'historique ou de blame Git, pas de gestion des branches dans l'interface.
- Encodage UTF-8 seulement, fichiers de 20 Mo au plus.
