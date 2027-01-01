# Inser natif · référence détaillée

Ce document garde le détail, en français, de ce que le [README](../README.md) résume en anglais :
comportements de l’interface, harness, mises à jour, outillage. Les chemins cités sans lien
(`crates/…`, `tools/…`) partent de la racine du dépôt.

Sur un Mac avec puce Apple, suivez le [guide de la préversion](../README.md#local-preview).
Lancez `Inser.app` depuis le dossier de compilation. Son profil `dev.inser.app.preview`
reste distinct de celui de l’application installée. Les versions de distribution
utilisent [le catalogue signé](installation-commande.md).

Consultez le
[guide de démarrage en français et en anglais](../GETTING_STARTED.md). Il explique l’installation,
la première sauvegarde, la configuration de Codex, les données locales et l’assistance publique.
Le menu **Aide** donne accès au guide, aux licences et au formulaire de signalement.

Éditeur de code de bureau avec un mode Agents, en **Rust de bout en bout** : interface GPUI
(`gpui-kit` 0.12), sans webview ni JavaScript. Réécriture de `../inser` (Tauri 2 + React 19)
avec la même direction UX/UI : châssis graphite, panneaux arrondis cerclés d'un filet, un seul
accent. Voir [DESIGN.md](../DESIGN.md) et [PRODUCT.md](../PRODUCT.md).

## Template, langue et taille du texte

Réglages → Apparence → Template propose deux dispositions du mode Agents : **Classique** et
**Studio** (une seule ligne d'en-tête, une carte par session comme dans T3 Code). Le choix est
immédiat.

L’interface démarre en anglais. Dans les deux modes, ouvrir **Settings → Appearance → Language**,
choisir **Français** et relancer inser. Pour revenir à l’anglais, ouvrir **Réglages → Apparence →
Langue** et choisir **English**. Le choix reste commun aux deux modes. Les messages des agents,
les fichiers et les sorties des commandes gardent leur langue d’origine.

La taille du texte varie de 12 à 17 px, avec une base de 13 px. Le fil et le champ de saisie
utilisent alors 15 px avec un interligne de 24 px. L’éditeur et le terminal ont chacun leur
réglage. Voir les [mesures typographiques et les contrôles de traduction](reviews/2026-12-12-typographie.md).

## Deux modes

- **Editor** : ouvrir un dossier (local ou distant par SSH), trouver un fichier, l'éditer,
  l'enregistrer. Explorateur multi-dossiers, groupes d'éditeurs, palette de commandes, recherche
  dans le projet, terminal intégré, Git, serveurs de langage (LSP), aperçu Markdown.
- **Agents** permet de confier des tâches à un moteur de code, de répondre à ses questions,
  d’approuver ses demandes et de relire ses changements. Les moteurs, le suivi des missions et
  les réglages disponibles dépendent des capacités annoncées par le harness connecté.

Le détail du périmètre et des limites est dans [PRODUCT.md](../PRODUCT.md) ; le langage visuel et
ses tokens dans [DESIGN.md](../DESIGN.md).

### Retrouver une session, une commande ou un fichier

Dans **Agents**, **⌘⇧K** ou **⌘K** ouvre la palette. Sous Windows et Linux, utilisez Ctrl à la
place de ⌘. Tapez un titre, un projet ou des mots d’une conversation déjà chargée.
**>** limite la recherche aux commandes et aux réglages. **#** limite les résultats aux sessions
et inclut les archives. Les flèches changent la sélection, Entrée l’ouvre et Échap revient au brouillon.

- **⌘.** ou le bouton à deux couches dans la barre de titre ouvre le sélecteur. Les demandes de
  réponse viennent en premier. Gardez ⌘ enfoncée et répétez le point pour avancer, puis relâchez
  ⌘ pour ouvrir la sélection. **⌘N** commence une nouvelle session dans le projet actif.
- **⌘P** montre les fichiers récemment consultés dans la session. Tapez un nom ou un chemin pour
  chercher dans son dossier. Quand le moteur ne fournit pas l’onglet Fichiers, la recherche utilise
  les dossiers ouverts dans **Editor**.
- **←** revient à l’accueil quand le champ est vide. Dans les réglages, l’historique et les fichiers,
  Retour arrière fait de même.

### Ranger ses sessions (Studio)

La barre latérale de Studio reprend celle de T3 Code. Les sessions à traiter ou à relire sont en vue,
une carte chacune, avec leur état : **Working**, **Approval**, **Input**, **Failed**, **Woke** ou
**Done**. Au bas de la barre, trois sections se déplient :

- **Working** : les sessions dont l’agent travaille. Elles reviennent en vue quand il a fini.
- **Snoozed** : celles que vous avez reportées, jusqu’à l’heure choisie.
- **Settled** : celles dont vous avez fini. Une session s’y range d’elle-même après 7 jours sans
  activité, ou quand sa pull request est fermée. Lui écrire la remet en vue.

Passez le pointeur sur une carte pour **Snooze** et **Settle**, ou faites un clic droit. **Undo**, au
pied de la barre, annule le dernier rangement pendant 5 secondes. Le moteur, la file d’attente et le
worktree de la session ne changent pas. **Archive** reste à part : une session archivée quitte la
liste et se retrouve dans **Settings → Archived**.

Le bouton de filtre limite la liste à un projet (Maj+clic pour plusieurs), en ajoute un ou ouvre ses
actions. L’arbre des projets reste disponible : commande **Group sessions by project** de la palette
(⌘K). Les compteurs d’usage sont dans **Usage**, au pied de la barre.

Dans **Studio**, déposez une carte en haut de la liste pour l’épingler. Faites-la glisser
parmi les cartes épinglées pour les réordonner ou plus bas pour la détacher. Vous pouvez
aussi la déposer sur **Classées**. Pour un rappel, ouvrez le menu de report et choisissez
**Personnaliser…**. Vous pouvez indiquer une heure locale dans le calendrier ou une durée.
Au réveil de l’application, les sessions dont l’échéance est passée reviennent dans la liste.

### Consulter une session et la déplacer

Dans **Agents**, **Session panel** (Ctrl+Maj+B, ⇧⌘B sur Mac) affiche la fiche de la session
active. Elle s’ouvre à droite du fil, par défaut, quand il reste assez de place pour lire à côté.
Fermez la colonne pour mémoriser ce choix pour la session. Si la place manque, utilisez le
même bouton, le raccourci ou la commande **Agents: Toggle session panel** de la palette
(Ctrl+Maj+P, ⇧⌘P sur Mac). La fiche flotte alors en haut à droite du fil. Vous pouvez y
consulter les pull requests, les serveurs locaux et la bibliothèque. Faites défiler son
contenu avec la molette ou les touches Page précédente et Page suivante.
Échap, un clic extérieur ou le même bouton la referment sans changer votre choix de colonne.
Dans les deux fenêtres, la fiche flottante se masque dès que le clavier revient dans le
corps du fil. Le contrôle atteint garde le focus. La fiche reste ouverte dans l’en-tête
et la recherche. Échap ferme d’abord le dialogue, le menu ou la recherche, puis la fiche
si elle est encore visible. Ces fermetures laissent le tour en cours. Pour
l’arrêter, utilisez le bouton d’arrêt ou appuyez de nouveau sur Échap dans le champ
du message une fois les superpositions fermées. Réduire la fenêtre ou changer de session
n’ouvre jamais la fiche flottante. Quand la colonne tient de nouveau, elle reprend son état.

Une surface ouverte depuis la fiche, comme la fusion ou la préparation d’une correction, reste utilisable jusqu’à
sa fermeture. Une correction confirmée va au bout même si la fiche ou son onglet se ferment :
elle part une fois, ou son refus se lit dans la fiche et au-dessus du compositeur du fil.

Quand un tour est en cours, la correction du fil attend dans la file. Si la révision, le
compte ou la liaison ont changé, ou après redémarrage, la file la retient. Choisissez
**Préparer de nouveau** sur sa ligne puis relisez la PR dans la fiche. Sélectionnez les
sources à jour et vérifiez la consigne. La confirmation remplace l’attente sous la même
clé, à son rang. Si la réponse du harness manque, vérifiez le journal depuis la file.
Seul un reçu concordant lève cette incertitude.

La file conserve les corrections marquées dans `agents/compose/queue/corrections/`,
un fichier JSON par clé comme pour les autres messages. Les versions antérieures ignorent
ce sous-dossier, même en réécrivant la file ordinaire. Les entrées créées avant le marquage
gardent leur comportement d’origine. Fermez une version avant d’en ouvrir une autre sur les
mêmes données. Les écritures simultanées et l’ordre entre versions ne sont pas garantis.

**Show context panel** (Ctrl+Alt+B, ⌥⌘B sur Mac) ouvre la colonne de revue. Dans la fenêtre
principale, le bouton de la fiche passe alors dans l’en-tête du fil actif.

La fiche montre les mêmes lignes avec Kernel et avec Bash lancé sur cette machine : le dossier de la
session (un clic l’ouvre dans **Editor**), **Open in Finder**, puis, dans un dépôt Git, la branche et
le total des changements. La pull request et les serveurs locaux n’apparaissent que s’il y en a.
Les images produites par le dernier tour s’y ajoutent. Avec un Bash distant, la fiche ne lit aucun
dossier de cette machine.

**Customize panel** permet de déplacer ou masquer les sections et d’en afficher d’autres : **Actions**
(publier, lier une pull request, saisir une adresse locale), la bibliothèque, la session (état,
modèle, contexte, chemin à copier), les dernières actions, le quota du compte ou la dernière réponse.
Ces choix valent pour toutes les sessions. **Refresh panel** apparaît au survol. Fermez la fiche avec
son bouton **Session panel** ou le raccourci.

Pour détacher une session, choisissez **Move to new window** dans son menu ou utilisez
Ctrl+Maj+N (⇧⌘N sur Mac) dans le fil actif. Ce raccourci fonctionne aussi dans une fenêtre
secondaire qui contient plusieurs onglets. Vous pouvez faire glisser la session depuis la
liste, son titre ou son onglet vers le bureau. La recherche, le brouillon et la position
de lecture suivent le fil. Un clic dans la liste ramène sa fenêtre au premier plan.

Dans une fenêtre secondaire, Ctrl+Tab parcourt les onglets et Ctrl+W (⌘W sur Mac) ferme
l’onglet actif. **Move to main window** replace la session dans la fenêtre principale.
Fermer un onglet ou une fenêtre secondaire conserve le brouillon, la file et le tour en cours.

Déposez une session dans une autre fenêtre secondaire pour l’ajouter comme onglet, ou sur
un bord de la zone des fils pour partager la fenêtre principale. Sous Wayland, le compositeur
ne fournit pas la position des autres fenêtres. Utilisez les commandes de déplacement et de
retour pour passer d’une fenêtre à l’autre.

### Relire des changements et les citer

Dans **Changements**, choisissez la portée en haut à gauche. Pour une branche ou un
commit, saisissez une partie du nom, du sujet ou de l’identifiant. Échap conserve la
comparaison précédente. **Non commité** inclut les fichiers non suivis. Une ligne marquée
**Dépôt Git** représente un dépôt imbriqué. Son contenu reste en dehors du diff.
Les compteurs peuvent couvrir davantage de lignes que l’extrait affiché.

Depuis le champ d’une session, **⌘D** ouvre les changements. Si leur onglet est déjà
visible, le panneau se masque et conserve sa portée. **⌥⌘E** ou **Agrandir le panneau**
donne toute la place à l’onglet courant. Utilisez de nouveau ce raccourci pour retrouver
la largeur précédente. Avec deux volets, choisissez celui du fichier dans le menu en haut
du panneau. Chaque volet garde son brouillon et sa comparaison.

La carte **Changements de la session** au bas du fil et la fiche de session rouvrent
la portée **Session**. Un clic sur un nom déplie ce fichier. Pour comparer à une autre
référence, choisissez la portée selon ce que vous voulez relire.

| Portée | Ce que montre la comparaison |
| --- | --- |
| **Changements vs** une branche | De l’ancêtre commun au dossier actuel, y compris les fichiers non suivis. |
| **Historique vs** une branche | De l’ancêtre commun au dernier point de la session ou au commit courant. |
| **Commit seul** | Les changements du commit par rapport à son premier parent, ou tous ses fichiers pour le premier commit. |
| **Depuis un commit** | Les changements entre ce commit et le dernier point de la session ou le commit courant. |

**Autre branche…** propose les branches locales et les références distantes que Git connaît
déjà sur cette machine. Cette recherche ne contacte aucun serveur. Pour deux noms identiques,
choisissez la ligne **Locale** ou **Distante**. Après une mise à jour des références dans
le dépôt, cliquez sur **Recharger**.

Lorsque le fil ne dispose que d’un commit de départ, les écarts avec ce commit peuvent
inclure des modifications qui existaient déjà. L’infobulle de portée précise la comparaison.
Une bannière signale une vue conservée pendant une déconnexion.

Sous Kernel, **Dernier tour** et **Tour** comparent les points du journal. Sous Bash local,
ces portées comparent les fichiers visibles au début et à la fin du tour. Elles incluent
les autres écritures survenues dans le même dossier pendant cet intervalle. Les retouches
ultérieures restent visibles dans **Non commité**. Si le dernier relevé manque, **Tour**
peut encore proposer des tours plus anciens.

Bash conserve en mémoire jusqu’à vingt relevés récents par session, dans la limite de la
place disponible. Fermer le démon les efface. Les gros projets peuvent dépasser les limites
de lecture. Le nombre de fichiers non comparés n’indique pas combien ont changé. Annuler
un message masque son relevé. Le rétablir peut le rendre de nouveau consultable. Ces relevés
ne permettent pas de rétablir les fichiers.

Le panneau affiche trois lignes de contexte de chaque côté des changements. Un clic sur
le séparateur révèle jusqu’à cent autres lignes du même relevé, même si le dossier a changé
depuis. Un fichier devenu visible par un changement de règle d’exclusion peut figurer parmi
les fichiers non comparés. Si une lecture dépasse son délai, le tour continue sans relevé.
Hors connexion, la portée Session peut afficher sa dernière lecture. Les portées de tour
indiquent que le relevé est indisponible.

Choisissez une ligne ou une sélection dans le diff pour écrire une remarque. En vue côte
à côte, le numéro de gauche vise le texte d’avant et celui de droite le texte d’après.
La remarque rejoint le brouillon. Relisez-la avant d’envoyer. Si le fichier a changé,
vérifiez les lignes proposées avant de la rattacher.

Dans **Fichiers**, déposez un fichier ou un dossier sur le message pour insérer un lien
relatif. Pour citer son contenu, sélectionnez les lignes dans l’aperçu puis choisissez
**Ajouter au message**. Dans une réponse de l’agent, sélectionnez le passage et choisissez
**Citer dans le message**. Vous pouvez joindre une consigne à chaque citation.
**⌘F** sur le code cherche dans le fichier, **⌘F** sur le brouillon cherche dans le fil.
Entrée et Maj+Entrée passent d’une occurrence à l’autre. Échap ferme la recherche.

### Mettre un brouillon de côté ou poser une question

Dans le champ d’une session, **⌘S** met la demande de côté sans l’envoyer. Le bouton
**Brouillons mis de côté** permet de reprendre une demande dans cette session.
Si le champ est occupé, **Garder et reprendre** met d’abord le texte actuel de côté.
Les brouillons ainsi conservés restent sur cette machine. Pour guider un tour en cours
avec une consigne simple déjà en file, choisissez la flèche **Guider le tour** sur cette
ligne. Les pièces et les changements de réglages peuvent empêcher le guidage.

Dans un fil existant, écrivez `/side` ou `/btw` suivi de la question. Entrée ouvre un
brouillon dans le chat latéral. Relisez la question puis envoyez-la depuis le chat.
Le chat travaille en lecture seule et consomme du quota. Quand vous travaillez dans une
copie, le chat doit pouvoir en vérifier l’identité. Si elle a été libérée puis recréée,
ouvrez un nouveau chat pour la nouvelle copie.

Avec `/fork` seul, un hôte compatible vous propose de partir de la dernière réponse.
Vérifiez le numéro de la réponse, le texte et les fichiers avant de confirmer.

### Continuer à partir d’une archive

Dans une nouvelle session, ouvrez le menu du projet puis **Importer un historique
Codex ou Claude…**. Vérifiez le dossier de destination avant l’import. Le fichier
d’origine reste intact. L’archive indique les messages écartés ou raccourcis.

Ouvrez le fil importé. Sélectionnez les messages à reprendre, ou utilisez
**Reprendre les derniers échanges** pour prévisualiser jusqu’à trois échanges,
six messages et 20 000 caractères. Échap revient à la sélection manuelle.
**Créer le brouillon** copie le texte affiché. Relisez-le avant de l’envoyer
dans une nouvelle conversation. Le compte et la session d’origine restent séparés.

### Continuer un fil et retrouver un état antérieur

- **Plan et question**. Dans un fil en veille, relisez la proposition avant de la valider
  ou de la faire modifier. Après une relance ou un changement de fenêtre, vérifiez la
  réponse conservée. Rouvrir la session ne confirme rien à votre place.
- **Objectif**. Sous Kernel, si la fonction est activée, commencez le message par
  `/goal`. Fixez vos limites avant de lancer l’objectif. La durée compte le temps actif.
  Une pause suspend les relances. Le tour déjà commencé peut encore consommer des jetons.
  Sous Bash, retirez `/goal` pour envoyer le texte comme message ordinaire.
- **Contexte**. Ouvrez la jauge quand le fil est au repos. Si le moteur ou Kernel le permet,
  **Réduire le contexte** conserve le fil consultable et le brouillon. La première mesure
  suivante peut déjà inclure un autre tour. Dans ce cas, le gain de la réduction reste inconnu.
- **Repartir sans les échanges précédents**. Dans un fil Claude Code compatible, sous
  Kernel ou Bash, écrivez `/clear` seul et appuyez sur Entrée. La prochaine réponse
  commencera une nouvelle conversation. Le choix reste affiché après une relance.
  Vous pouvez encore cliquer sur **Garder le contexte** sans perdre votre brouillon.
  Seul l’envoi explicite d’un texte démarre la nouvelle conversation. Le fil reste
  consultable et les fichiers restent accessibles. Cette commande n’efface aucune
  donnée. Si le moteur ou la session ne le permet pas, Inser explique le refus.
- **[Revenir à un message](annuler-un-tour.md)**. Vérifiez le numéro du message et le sort
  des fichiers avant d’annuler. Laissez **Garder mes fichiers** pour ne changer que la
  conversation. **Rétablir** revient sur l’annulation tant qu’aucun nouveau message n’est parti.
  Pour conserver le fil d’origine, choisissez **Dans une nouvelle session** si l’hôte
  le propose. Sous Bash, les deux conversations partagent alors les fichiers du projet.
  Avec **Réutiliser le texte**, vous pouvez reprendre un message dans votre brouillon
  sans changer l’historique.

## Le harness du mode Agents

`inser-core` lance le programme déclaré par le paquet avec `--stdio`. Avant chaque lancement,
il contrôle le manifeste `harness.json`, la cible, le protocole et les empreintes SHA-256 des
fichiers du paquet. Voir [le chargeur](../crates/inser-core/src/harness/package.rs).

### orcharness en développement

Le harness du mode Agents est orcharness, développé dans le dépôt
[makescape/orcharness](https://github.com/makescape/orcharness). Son daemon s’appelle
`orcharness-kerneld` (le Kernel) et parle le protocole RPC 4. Le paquet
[épinglé pour chaque plateforme](../RELEASE.md#kernel-orcharness-épinglé)
est contrôlé avant lancement. La préversion locale pour Mac embarque ses deux hôtes.
Un paquet local peut se choisir avec `INSER_HARNESS_PACKAGE` pointant sur le dossier qui
contient `harness.json`. On peut aussi l’installer depuis Réglages › Application. Le paquet
d’identifiant `orcharness` reste hors du catalogue signé historique. Utiliser uniquement des
paquets de provenance vérifiée. Le daemon doit confirmer le protocole du manifeste.

Sur Mac ou Linux, si les dépôts sont voisins, `make dev HARNESS=dev` utilise le code de
`../orcharness` et le recompile à chaque changement, sans relancer l’app. `HARNESS=latest`
revient au harness d’un Inser publié. Sans `HARNESS`, le dernier choix est repris. Une
compilation ratée laisse le paquet précédent en service. Le paquet reste sous `target` et
les exécutables de développement le vérifient au démarrage. `make dev-harness` compile une
seule fois et choisit `dev`, `make dev-harness-off` retire ce paquet et choisit `latest`, sans
modifier le profil. La variable `INSER_HARNESS_PACKAGE` reste prioritaire. Les profils de
test isolés ignorent ce choix local.

Le noyau en mode stdio a besoin d’un accès exclusif à son profil. Par défaut, inser utilise
`~/Library/Application Support/dev.inser.app/orcharness` sous macOS ou
`<INSER_DATA_DIR>/local/orcharness` si la racine des données est personnalisée. Une valeur
explicite de `ORCHARNESS_KERNEL_DATA` prime sur ce choix. Ne pas la faire pointer sur le
profil actif d’orcli ni sur celui d’une autre instance. Les arguments `--data` dans le
manifeste RPC 4 sont refusés. Aucune migration automatique des sessions d’orcli.

Les drapeaux expérimentaux du Kernel se règlent dans le `flags.json` de son profil, par
`ORCHARNESS_KERNEL_FLAGS` (`nom=on,nom=off`, prioritaire sur le fichier) ou par `--flag`.
Réglages › Développement nomme la variable du harness connecté : `ORCHARNESS_KERNEL_FLAGS`
en RPC 4, `TERMORCHARNESS_FLAGS` pour un paquet historique RPC 1 ou 2.

Un paquet qui épingle aussi `bin/orcharness-bash` (`.exe` sous Windows) dans ses `files`
offre le choix du harness : Réglages › Application, ligne « Harness », Kernel ou Bash
(gardé dans `<data_dir>/agents/inser.agents.harness.json`, clé `kind`, à côté du canal).
Bash se lance depuis le paquet par `bin/orcharness-bash --data <profil Bash> --stdio`, sur son
propre profil : `…/dev.inser.app/orcharness-bash` sous macOS, ou
`<INSER_DATA_DIR>/local/orcharness-bash`. `ORCHARNESS_BASH_DATA` le remplace (inser le passe en
`--data`) ; un dossier égal au profil du Kernel est refusé. inser vérifie comme pour le Kernel
que le daemon répond en RPC 4, puis qu’il s’annonce `orcharness-bash` avec `available=true`.
Si le paquet n’a pas Bash, si le bac à sable est indisponible (`sandboxReason`) ou si Bash ne
démarre pas, le Kernel du même paquet tourne à sa place et la raison s’affiche (notification,
ligne « Harness », étiquette jaune de la barre de titre), jamais en silence. Changer de harness
redémarre le daemon ; avec des tours en cours, la page demande d’abord. Chaque harness garde
ses sessions dans son profil : la liste montre celles du harness qui tourne. Quand le paquet
offre les deux, la barre de titre (ou le pied de la barre latérale) dit lequel tourne.

Dans le mode Agents, les sessions de ce profil sont consultables après un redémarrage.
Choisir un moteur avant de reprendre une session si le journal ne permet pas de l’identifier.
Les modes sont Auto, Plan et Yolo (`full` pour le harness), selon le modèle. Une ancienne
préférence ou session Ask est signalée et passe en Plan quand il existe.

Avec Claude Code en Auto, Kernel comme Bash, Docker peut s’exécuter avec les droits de
votre compte, sans carte, quand le classifieur de Claude Code l’autorise. Cela vaut pour
un tour envoyé depuis la fenêtre, avec une version d’Orcharness qui le permet ; sinon la
carte Docker reste demandée.

### Où travaille l’agent, et `/wt`

L’agent travaille dans le dossier du projet, sous Kernel comme sous Bash. La ligne au-dessus
du message le dit avant l’envoi. Il n’y a plus de choix entre Worktree et Dossier.

Pour travailler à part, tapez `/wt` dans le message puis Entrée, ou choisissez **Worktrees…**
dans le menu du projet. La fenêtre liste les copies de travail Git du projet :

- **Choisir une copie** y place le brouillon. Depuis une session, `/wt` ouvre un nouveau
  brouillon dans la copie choisie ; la session en cours ne change pas de dossier.
- **Nouveau worktree** prend le nom écrit, ou celui proposé d’après le message. Rien n’est créé
  avant l’envoi. Le dossier est `<projet>.worktrees/<nom>`, sur la branche `wt/<nom>`, depuis le
  dernier commit : les modifications en cours restent dans le dossier de départ.
- **Supprimer** retire une copie propre sans question et garde sa branche si elle a des commits non fusionnés.
  S’il reste des fichiers non commités ou des commits sans branche, Inser les montre et demande
  confirmation. Une copie où une session travaille ne se supprime pas.

Les fichiers ignorés par Git (`.env`, par exemple) ne suivent que s’ils sont nommés dans
`.worktreeinclude`, à la racine du projet, avec la syntaxe de `.gitignore`.

Si une session travaille déjà dans le même dossier, Inser prévient et propose `/wt`.

Le Kernel peut demander une copie pour les travailleurs, une correction de pull request
ou un projet de plus de 20 000 fichiers. Pour des travailleurs qui écrivent, il lui faut
un dépôt avec un commit et une copie de coordination autorisée. Un `/wt` partage le
répertoire Git du projet. Si Kernel le refuse après une session sur place, changer de
branche ou créer une autre copie liée ne résout rien. Choisissez un autre dépôt ou
désactivez **Travailleurs** pour continuer sur place.

Pour récupérer l’espace d’une copie de session gérée par Kernel ou par Bash local sur
Mac, choisissez **[Libérer la copie…](liberation-copie.md)** et relisez l’aperçu.
Une fois la demande envoyée, **Fermer** masque le suivi et laisse l’opération se terminer.
Le dossier d’origine reste intact. Consulter le fil laisse la copie libérée.
Un nouveau message dans le fil permet de la recréer.

Sous Bash, la copie doit être identique au commit de départ. Si son emplacement a été
réutilisé, l’envoi est refusé. Vérifiez le dossier, puis choisissez **Modifier** dans la
file pour relire le message et confirmer son envoi. Aucun fichier occupant le chemin
n’est remplacé.

Quand Bash conserve des copies de sous-agents après la suppression d’une session,
ouvrez `/wt` dans le même projet puis **Retrouver les copies conservées**. Cette liste
indique où retrouver les fichiers. Elle ne modifie aucun dossier.

`/wt` agit sur les dossiers de cette machine. La commande est absente quand le daemon Bash
tourne sur une autre.

### Cas du daemon Bash

L’interface reconnaît le profil `orcharness-bash` annoncé par `harness_status` en RPC 4.
Un projet est obligatoire. Par défaut, l’agent y travaille sur place. Avec un hôte local
compatible, choisissez **Utiliser une copie de session** dans le menu du projet pour
démarrer dans une copie au commit indiqué. Les changements non commités restent dans
le projet. La copie est créée lors de l’envoi. Un changement de projet ou d’hôte
suspend ce choix jusqu’à sa vérification ou son annulation explicite.
Supprimer une session dont Bash avait créé le worktree garde ce worktree s’il contient du
travail inachevé (`deleteProtocol` 2) ; les versions plus anciennes l’effacent, et la fenêtre
de suppression le dit.
Les pièces jointes et les actions absentes du daemon sont masquées. Le chat latéral
reste en Plan sur le dossier de la session.

- **Plan** garde le projet en lecture seule et bloque le réseau des commandes.
- **Auto** ouvre sans carte les registres publics de paquets (npm, PyPI, crates.io, Go).
  Une commande que le classifieur de Claude Code autorise joint aussi tout autre hôte
  public sans carte. Avec les autres moteurs, chaque nouvel hôte demande votre accord :
  « Autoriser pour ce tour » couvre les connexions parallèles et les suivantes vers cet
  hôte jusqu’à la fin du tour. Vous pouvez toujours refuser ou n’autoriser qu’une connexion.
  Une carte Docker montre l’avertissement du harness en entier, la commande et son
  dossier ; « Autoriser pour ce tour » couvre les commandes Docker suivantes du tour.
  Passer en Yolo ne répond jamais à une carte Docker.
- **Yolo** permet l’écriture et autorise les commandes à joindre ce seul registre
  en HTTPS sans confirmation. Le tunnel peut aussi transmettre des données au registre.
  Les anciens paquets sans cette option gardent Yolo hors ligne et Auto par connexion.

**Sous-agents et recherche web.** Sous Bash, Codex et Claude Code lancent leurs propres
sous-agents, dix à la fois au plus, comme dans T3 Code. Chacun a les droits de la session et
travaille dans le même dossier ; tous s’arrêtent avec le tour. Le fil montre une ligne par
sous-agent, un clic ouvre sa fiche (voir
[Plusieurs sous-agents dans un même fil](plusieurs-agents-par-fil.md)). Ces deux moteurs cherchent
aussi sur le web par leur fournisseur, sans carte, en Plan aussi. Une commande qui joint un site,
elle, demande toujours une carte en Auto. Grok, OpenCode et les agents ACP n’ont ni l’un ni l’autre.
Tout moteur peut en revanche confier du travail à n’importe quel autre moteur installé et connecté,
dans le même fil : il suffit de le demander. Claude Code y utilise la connexion de la machine.
Une session Codex ouverte avec une version plus
ancienne reste sans ces sous-agents : ouvrez-en une nouvelle. Un paquet
Orcharness sans `subagentsProtocol` n’en a pas non plus. Sous le Kernel, `delegate` lance dix
sous-agents par appel, en lecture seule. Eux aussi cherchent sur le web sans carte, en Plan aussi. Un
sous-agent qui lit un fichier secret, ou dont la session en a lu un, perd cet accès avant que son
modèle ne voie le contenu.

Sur Mac, Bash utilise les outils visibles dans le bac à sable et place les verrous de
pnpm dans le dossier temporaire privé du tour. Les règles du projet pour les scripts
d’installation restent en vigueur. Si pnpm signale `ERR_PNPM_IGNORED_BUILDS`,
vérifiez les scripts concernés avant de décider lesquels autoriser.

Sur Mac, pnpm 12 réutilise par défaut le magasin `node_modules/.pnpm-store` du projet
entre deux messages. Un magasin explicitement choisi dans le projet reste prioritaire.

Si vous changez de mode pendant un tour Bash, le champ de saisie indique le mode actif
et celui du prochain message. Une demande HTTPS en attente exige toujours votre décision.
Dans le champ de saisie, Échap et Maj+Échap arrêtent le tour Bash entier. Les fichiers
déjà écrits restent en place. Si le champ est vide après une interruption, « Préparer
la reprise » propose un message modifiable. Précisez l’étape à reprendre et envoyez
le message avec Entrée. Vous pouvez aussi écrire directement votre propre message.

En mode Dossier, Bash peut travailler sans Git. Le harness local ne propose aucun diff
si le dossier est hors d’un dépôt. Si Git ne peut pas lire un dépôt existant, le bouton
« Relire le diff Git » actualise uniquement l’aperçu des fichiers après réparation.

Le binaire Bash 0.1.5 (archive Orcharness `v0.4.7:bash`) testé
avec Bubblewrap tourne sous Linux et écoute sur un socket Unix. Pour la
[recette](reviews/2026-12-12-ade.md), un relais temporaire a relié les flux standard
d’Inser à ce socket ; ses chemins de projet sont alors ceux de l’hôte Linux (saisis, pas
choisis dans la fenêtre du système). Cette version d’Inser ne fournit pas de transport SSH pour
ce daemon. Les réglages Remote SSH du mode Editor sont indépendants.

Un paquet qui livre `bin/orcharness-bash` le fait lancer par inser lui-même (voir
« orcharness en développement ») : ce Bash travaille sur les dossiers de cette machine, choisis
dans la fenêtre du système. Il sert `claude-bash`, `codex`, `grok`, `opencode` et `openrouter`
(OpenCode et OpenRouter nommés tels quels, logos compris) ; un moteur sans modèle ou dont le
catalogue échoue n’empêche ni la connexion ni les autres. La page Fournisseurs reste masquée
sous Bash : la clé d’OpenRouter ne s’y règle pas tant que le daemon Bash n’expose pas de
méthode pour cela.

### Agents ACP

Sous le Kernel comme sous Bash, Inser propose les agents de la machine qui parlent
l’[Agent Client Protocol](https://agentclientprotocol.com) à côté de Codex, Claude Code, Grok et
OpenCode. Rien n’est à activer : un agent du registre ACP officiel (Gemini CLI, GitHub Copilot, Cursor,
Goose, Qwen Code, Kimi Code…) apparaît dès que son programme est installé. Relancez Inser après une
installation. Pour un agent absent du registre, déclarez-le dans
`~/.config/orcharness/acp-agents.json` :

```json
{"agents": {"mon-agent": {"name": "Mon agent", "command": "mon-agent", "args": ["acp"],
  "inherit": ["MON_AGENT_API_KEY"], "login": [".mon-agent/auth.json"]}}}
```

Seul `command` est obligatoire. `inherit` nomme les variables d’environnement à transmettre, `login`
les fichiers de connexion du dossier personnel. Connectez-vous d’abord avec le programme de l’agent.
Sur Mac, l’agent atteint aussi le trousseau, où plusieurs de ces programmes gardent leur connexion.

Inser ne connaît pas les outils propres à ces agents. Le système cache donc le projet et le dossier
personnel à leur processus : ils ne lisent et n’écrivent que par les outils du harness, avec les
mêmes modes, cartes et journal que les autres moteurs. Un agent qui insiste avec ses propres outils
est rappelé à l’ordre trois fois, puis arrêté. Leur accès au réseau reste ouvert. Un agent sans logo connu porte une
icône de robot. Sous Windows, ces agents ne démarrent pas.

### Catalogue historique (ex-termorcharness)

Avant orcharness, le harness s’appelait termorcharness (daemon `termorcharnessd`, RPC 1 et 2).
Les paquets historiques RPC 1 et 2 conservent le catalogue signé (Ed25519) du dépôt public
[makescape/termorcharness-releases](https://github.com/makescape/termorcharness-releases), un par
canal, lus sur sa branche `main`. Ces noms de dépôt et de fichiers restent tels quels, car le
client les lit encore :

| Canal | Catalogue |
| --- | --- |
| Stable (par défaut) | `termorcharness-catalog.json` |
| Dernière | `termorcharness-catalog-latest.json` |

Le canal se choisit dans Réglages › Application (gardé dans
`<data_dir>/agents/inser.agents.harness.json`) ; c'est le même pour inser lui-même (voir « La mise
à jour d'inser »). En changer relit les deux catalogues ; jamais de retour à
une version plus ancienne : passer de Dernière à Stable garde la version installée tant que Stable
n'en a pas de plus récente, et la page le dit. Chaque entrée peut porter ses notes (les sujets des
commits depuis la version précédente) et sa date de publication. Le harness s'appelait codeharness :
un paquet installé depuis son ancien catalogue démarre encore, et le dossier des paquets a gardé ce
nom (`codeharness`, dans les données locales d'inser).

#Dans Réglages → Application, la section des appareils associés indique la disponibilité du transport.
La [recette d’association](association-appareils.md) vérifie invitation, portée et retrait sur un hôte simulé. Le poste ne propose aucune connexion mobile réelle dans cette version.

## La mise à jour

- **Premier lancement d’Agents.** La préversion Mac dispose d’un paquet intégré
  et d’un profil isolé. Pour un profil vierge hors préversion intégrée, l’épingle
  `0.1.7+5e09c64` (RPC 4) est commune à macOS Apple Silicon, Linux x64 et Windows x64.
  Inser vérifie la taille et l’empreinte de l’archive, chaque fichier et la réponse du
  Kernel à `--rpc-protocol`. Bash est fourni sur Mac et Linux. Les
  [détails de chaque paquet](../RELEASE.md#kernel-orcharness-épinglé) indiquent les empreintes.
  Un paquet déjà installé permet de lancer le service hors ligne. Les moteurs peuvent
  nécessiter une connexion et un compte.
- **Choix du paquet.** Un paquet local, tiers ou historique valide garde la priorité. La version
  épinglée évolue avec Inser. Les installations historiques RPC 1 et 2 suivent leur catalogue signé.
  Les autres plateformes conservent le parcours historique et la possibilité d’installer un paquet
  compatible à la main. Si le téléchargement échoue, l’écran propose de réessayer ou d’installer
  un paquet vérifié.
- **En arrière-plan.** Au démarrage puis toutes les heures, inser recherche une version compatible
  avec la source installée. Une seule préparation peut télécharger et vérifier le paquet à la fois.
- **La pastille** : au pied de la barre latérale du mode Agents, « Mise à jour du harness » et la
  version (ou « Téléchargement… 42 % »). Son panneau donne les notes et « Redémarrer pour mettre à
  jour » ; si des agents tournent, il les compte et le bouton dit qu'il les arrête.
- **L'écran de mise à jour** : téléchargement, vérification, redémarrage du harness, reconnexion,
  chaque étape réellement atteinte ; « Continuer en arrière-plan » pendant le téléchargement ; en cas
  d'échec, la raison et la fin du journal du daemon, « Fermer » et « Réessayer ».
- **Retour arrière** : le dernier paquet qui a démarré et répondu reste le paquet de repli
  (`fallback.txt`, jamais effacé par le ménage). Si la nouvelle version ne démarre pas ou ne répond
  pas à `server_version` en 60 s, inser revient au paquet précédent lorsqu’il utilise le même
  profil de sessions. Si les familles diffèrent ou que le profil reste incertain, l’application
  signale l’échec et attend un choix explicite. Pour retenter la version en échec, utiliser
  « Réessayer » ou « Rechercher une mise à jour ».

### Venir de termorcharness : reprendre ses sessions

Un utilisateur de termorcharness n’a rien à désinstaller. Au premier lancement, inser installe le
Kernel orcharness épinglé (voir « La mise à jour »). Le dépôt à suivre est
`makescape/orcharness`, le daemon `orcharness-kerneld`. Les variables `ORCHARNESS_KERNEL_DATA`
et `ORCHARNESS_KERNEL_FLAGS` remplacent `TERMORCHARNESS_DATA` et `TERMORCHARNESS_FLAGS`, que le
Kernel ignore. Les comptes se reconnectent depuis Réglages › Fournisseurs. Les sessions
existantes se reprennent ainsi :

Sur Mac avec puce Apple, si le Kernel d’inser n’a pas encore de dossier et que
termorcharness a un journal, inser affiche les deux chemins avant de démarrer.
La source est `TERMORCHARNESS_DATA` ou `~/Library/Application Support/termorcharness`.
La destination est `ORCHARNESS_KERNEL_DATA` ou le dossier `orcharness` d’inser.
Garde le dossier de Bash (`ORCHARNESS_BASH_DATA`) et celui d’orcli à part.
Le parent du dossier de destination doit exister. Ne crée pas la destination à la main.

- **Plus tard** ou fermer la fenêtre laisse les deux profils intacts. **Choisir un profil**
  rouvre la proposition. **Démarrer séparément** crée un profil indépendant.
  Si la destination existe déjà, même vide, inser la conserve et ne fusionne rien.
- **Reprendre une copie** demande de fermer termorcharness. Inser prend les verrous,
  vérifie l’espace libre et les empreintes des fichiers, puis ouvre la copie privée
  avec le Kernel avant de la rendre active en une opération. **Annuler** reste possible
  jusqu’à cette activation. Après une coupure, rouvre inser. Un dossier de préparation
  interrompu ne sert jamais de profil. En cas de refus, garde l’original et le diagnostic.
- La combinaison vérifiée est termorcharness `0.2.23` avec des sessions Codex en
  dossier simple et le Kernel Mac `0.1.7+5e09c64`. Les anciennes empreintes vérifiées
  restent admises pour les profils existants. Le projet
  reste au même endroit. Les références du journal au dépôt privé des checkpoints
  suivent la copie. Vérifie les comptes à reconnecter et les projets de confiance.
  Les nouveaux tours restent dans le profil Kernel. Pour revenir à l’ancien journal,
  quitte le Kernel et sélectionne à nouveau le paquet RPC 2 avec la source d’origine.
- Une autre version, un moteur inconnu, un worktree lié, un lien symbolique ou un
  format ambigu exigent une conversion prise en charge par Orcharness. Pour un
  ancien `mcp.json`, seuls une table vide ou des serveurs locaux simples désactivés
  sont convertis. Une déclaration active, des droits spécifiques ou des substitutions
  exigent une revue séparée. Ne modifie pas l’original pour contourner un refus.

### Installer un paquet à la main (le recours)

Réglages › Application › **Installer un paquet…** (ou le même bouton sur l'écran « Aucun harness
installé » ou « Le harness ne répond pas ») prend l'archive `.tar.gz` du paquet ou son dossier. inser
le vérifie, le copie dans son dossier de paquets, puis redémarre le harness dessus. **Retirer**
l'enlève ; les sessions du harness restent sur le disque. Un paquet altéré après coup n'est ni lancé
ni remplacé en silence : inser le dit et demande de le réinstaller ou de le retirer. Un paquet tiers
dont l'id est `termorcharness` ne bloque pas le catalogue : quand le canal en propose une version
plus récente, la pastille la propose, et l'installer retire le pointeur du paquet tiers (son dossier
reste comme repli jusqu'à ce que la nouvelle version réponde). Un paquet tiers d'un autre harness
reste hors catalogue.

Le paquet historique se construit dans le dépôt [termorcharness](https://github.com/makescape/termorcharness),
remplacé par `makescape/orcharness` :
`(cd claude-sdk && bun install --frozen-lockfile && bun run build)` puis
`bun scripts-package.ts --archive`, qui affiche le chemin de l'archive. Son paquet macOS ne
porte pas `--stdio` : inser l'ajoute, il ne parle au daemon que sur ses flux standard.
termorcharness parle le protocole RPC 2, sans le pilote OpenCode natif ni les expériences
d'orchestration : les pages de réglages qui en dépendent (OpenCode, Budgets, Repli de quota,
Planifications) sont masquées tant que le harness connecté n'offre pas leurs méthodes
(`server_methods`). Ses données vont dans son dossier par défaut
(`~/Library/Application Support/termorcharness`), ou dans celui de `TERMORCHARNESS_DATA`.

### Mentions restantes de termorcharness

Hors `docs/reviews/` et de l’historique des features (signalé « ex-termorcharness »), le nom
reste là où la compatibilité l’exige :

- le paquet historique RPC 1 et 2 : `termorcharnessd`, son journal `termorcharnessd.log`, son
  identifiant `termorcharness`, ses variables `TERMORCHARNESS_DATA` et `TERMORCHARNESS_FLAGS`,
  son catalogue `makescape/termorcharness-releases` et la reconnaissance de son profil ;
- le nom rendu selon le protocole (`settings::flags::harness_name`, et le mock en RPC 2) :
  termorcharness pour un daemon RPC 1 ou 2, orcharness en RPC 4 ;
- les alias du client bilingue (valeurs `termorcharness` et `termorcharness_copy` lues comme
  leurs équivalents orcharness, ancienne clé MCP `termorcharness.network`, outils
  `termorcharness.*` d’un daemon RPC 2), les identifiants de code historiques
  (`ProgramSource::Termorcharness`, `McpTermorcharness`…) et leurs tests ;
- la reprise d’un profil termorcharness (fenêtre « Retrouve tes sessions termorcharness »,
  avertissement des profils distincts dans Réglages › Application).

Partout ailleurs, l’interface dit « le harness » ou le nom annoncé par le paquet.

Pour le développement, `INSER_HARNESS_PACKAGE` pointe vers un dossier de paquet construit
localement et passe avant tout paquet installé. `INSER_HARNESS=mock` remplace le harness entier
par un mock du contrat (`crates/inser-agents/src/harness/mock/`).


## La mise à jour d'inser

inser lit son catalogue signé sur `https://inser-releases.pulseview.app/` (Cloudflare R2).
Il partage le choix du canal et les clés Ed25519 avec le harness historique.

| Canal | Catalogue |
| --- | --- |
| Stable (par défaut) | `inser-catalog.json` |
| Dernière | `inser-catalog-latest.json` |

Chaque entrée (`version`, `build`, `target`, `size`, `sha256`, `url`, et facultatifs `notes`,
`publishedAt`) désigne exactement `vX.Y.Z/inser-<cible>.tar.gz` sur ce domaine.
L’archive contient `inser.app/` à sa racine. Une build de release porte `INSER_BUILD=X.Y.Z+<commit court>` à la compilation
(`inser_core::app_update::BUILD` ; sans elle, `<version du workspace>+dev`). Jamais de retour à une
version plus ancienne.

- **Qui se met à jour** : seul un inser lancé depuis un bundle macOS (`…/inser.app/Contents/MacOS/inser`).
  Lancé par `cargo run` (ou depuis `target/`), c'est une build de développement : aucune lecture du
  catalogue, Réglages › Application dit qu'il se met à jour par git. Ailleurs que sous macOS, la mise
  à jour automatique est indisponible.
- **En arrière-plan** : au démarrage, au changement de canal, puis toutes les heures (ou sur
  « Rechercher une mise à jour »), inser lit le catalogue du canal ; une build plus récente pour la
  machine se télécharge (progression réelle), se vérifie (taille et SHA-256 du catalogue signé),
  s'extrait sous `<données locales>/app-update/<build>/inser.app`, puis le bundle est contrôlé
  (`Info.plist`, exécutable, `codesign --verify --deep --strict`, évaluation macOS par `spctl`).
  inser conserve la quarantaine éventuelle et répète les contrôles avant le remplacement.
  Le menu **inser → Rechercher une mise à jour…** fonctionne aussi depuis Editor.
- **La pastille** « Mise à jour d'inser » et la version, au pied de la barre latérale du mode Agents
  (au-dessus de celle du harness si les deux attendent) ; son panneau donne la date, les notes et
  « Redémarrer inser ». Le même bouton est dans Réglages › Application.
- **Le redémarrage** : inser vérifie d'abord qu'il peut écrire dans le dossier de son bundle (sinon il
  le dit et reste ouvert), puis lance un script détaché (`app-update/swap.sh`, journal
  `app-update/swap.log`) et se ferme. Le script attend la fin d'inser, met `inser.app` de côté
  dans un dossier privé `inser.app.swap.XXXXXXXX`, pose la nouvelle version à sa place (copie
  `ditto` si les volumes diffèrent) et la lance avec le même environnement et les mêmes
  arguments. La nouvelle écrit sa build dans `app-update/started.txt` une fois sa fenêtre ouverte ;
  l'ancienne n'est retirée qu'ensuite.
- **Retour arrière** : si la nouvelle version s'arrête ou n'écrit pas ce marqueur en 60 s, le script
  l'arrête, remet l'ancienne en place, la relance et écrit `app-update/rollback.txt` (build ratée,
  build restaurée, raison, fin du journal). L'inser relancé le dit dans Réglages › Application et ne
  repropose plus cette build, seulement une plus récente. La reprise utilise le reçu
  `app-update/swap.transaction` et sa copie dans le dossier privé. Le nettoyage laisse intacts
  les autres bundles et les dossiers voisins, y compris les anciennes copies `.old-*`.
- **Essais** : `INSER_APP_BUNDLE=<chemin d'un .app>` fait comme si inser tournait depuis ce bundle
  (le remplacement le déplace vraiment) ; `INSER_MOCK_APP_UPDATE=ready` ou `downloading` simule une
  version prête ou qui se télécharge (le redémarrage simulé ne ferme pas inser).

## Documentation

- [DESIGN.md](../DESIGN.md) : langage visuel, tokens (`crates/inser-ui/src/tokens.rs`) et mesures
  (`inser_ui::metrics`) — la référence de l'interface.
- [PRODUCT.md](../PRODUCT.md) : périmètre, feuille de route et limites.
- [docs/](README.md) : spécifications par fonctionnalité (critères d'acceptation AC-x.y),
  plans d'implémentation de l'app d'origine et relectures, avec la correspondance
  fichiers React → modules Rust.
- [design/](../design/logo/README.md) : le logo et la régénération des icônes (`assets/icons/`).
- [CONTRACTS.md](../CONTRACTS.md) : règles de portage et contrats entre crates.
- [RELEASE.md](../RELEASE.md) : publier l'app (`scripts-release.ts`, canaux Stable et Dernière sur R2,
  passerelle pour les installations 0.1.0 à 0.1.3).

## Makefile (GNU Make ; PowerShell sous Windows, sh sous macOS)

```powershell
make                      # liste les cibles
make dev                  # lance l'app et la relance à chaque modification (watchexec, installé au besoin)
make run                  # lance l'app une fois (debug)
make build                # exécutable optimisé : target\release\inser.exe (macOS : target/release/inser)
make package              # installateurs sous target\packager : NSIS et MSI, ou .app et .dmg sous macOS (cargo-packager, installé au besoin)
make release              # macOS : archive de release de HEAD sous target-release/ (voir RELEASE.md)
make stop                 # coupe l'app et le rechargement à chaud
make test / check / fmt   # tests, clippy, rustfmt
make gc / gc-dry          # nettoie le cache de compilation (ou montre ce qui serait supprimé)
```

Options : `ARGS=C:\un\projet` ou `ARGS=--agents` (arguments de l'app), `DATA=.data` (données
isolées au lieu de `%APPDATA%\dev.inser.app`, ou `~/Library/Application Support/dev.inser.app`
sous macOS), `MOCK=1` (harness simulé pour le mode Agents),
`CRUSH=0` (cargo seul, sans nettoyage). Exemple : `make dev ARGS=--agents MOCK=1 DATA=.data`.

## Cache de compilation (cargo-crush)

Cargo ne supprime jamais un artefact : chaque changement de version, de fonctionnalités ou de
toolchain laisse l'ancien dans `target\`, et les caches incrémentaux s'accumulent (33 Go
atteints pendant la migration). Toutes les cibles du Makefile qui compilent passent donc par
`cargo crush --keep 1` : après un build réussi, il supprime ce que ce build a rendu obsolète
(anciens hachages d'une même unité, caches incrémentaux au-delà de 3 par crate, unités
inutilisées depuis 14 jours). Rien n'est supprimé si le build échoue.

- `--keep 1` garde une variante de plus par unité : `build`, `test` et `clippy` alternent sans
  se recompiler l'un l'autre (sans lui, un `test` puis un `build` recompilaient 20 crates).
- `make gc` nettoie sans compiler (premier passage : 33 Go → 9 Go) ; `make gc-dry` simule.
- Un `cargo` lancé directement (ou par rust-analyzer) ne nettoie pas : `make gc` rattrape.

L'outil est vendu dans `tools/cargo-crush` : [cargo-crush](https://gitlab.com/akanoa-test/cargo-crush)
0.2.0 (MIT OR Apache-2.0), qui n'existe que pour Unix, porté sous Windows (identité de fichier
NTFS au lieu de l'inode : `tools/cargo-crush/WINDOWS.md`). `make crush` l'installe au besoin.

## Lancer sans make

Prérequis : Rust (la toolchain nightly est épinglée par `rust-toolchain.toml` tant que Rust 1.101
n'est pas stable — `gpui-pre-macros` utilise `str::trim_prefix`).

```powershell
cargo run -p inser-app                 # rouvre le dernier workspace
cargo run -p inser-app -- C:\un\dossier # ouvre ce dossier
cargo run -p inser-app -- --agents     # démarre en mode Agents
cargo build -p inser-app --release     # binaire target\release\inser.exe
```

Variables utiles :

- `INSER_DATA_DIR=<dossier>` : données dans ce dossier. Sans elle, inser lit et écrit
  `%APPDATA%\dev.inser.app` — **les mêmes données que l'app Tauri** (base des workspaces, session).
- `INSER_HARNESS=mock` : mode Agents sur un harness simulé (sans orcharness installé).
- `INSER_MOCK_APP_UPDATE=empty` simule un canal sans version d’inser pour la machine, y compris après une recherche manuelle.
- `INSER_MOCK_APP_UPDATE=ready|downloading` : une mise à jour d'inser simulée (pastille, page
  Application) ; `INSER_APP_BUNDLE=<.app>` : le mode bundle de la mise à jour d'inser, pour essai.

## macOS

L'app est née sous Windows ; ce qui diffère sous macOS tient en peu d'endroits :

- **Barre de titre** (`crates/inser-app/src/shell/title_bar.rs`) : les feux du système à gauche
  (la barre leur laisse la place, sauf en plein écran), pas de contrôles Réduire / Agrandir /
  Fermer. La barre déplace elle-même la fenêtre et son double-clic suit le réglage du système :
  macOS ne connaît pas les zones système de Windows. Un contrôle posé dans une zone de
  déplacement garde son appui avec `inser_ui::primitives::holds_press`.
- **Barre de menus** (`crates/inser-app/src/menus.rs`) : inser, Fichier, Édition, Présentation,
  Fenêtre, avec Cmd+Q, Cmd+H, Cmd+M. Quitter passe par la même confirmation que la fermeture
  de la fenêtre principale. Fermer cette dernière quitte l’app et ferme les fenêtres de session.
- **Raccourcis** (`crates/inser-ui/src/keys.rs`) : le code les écrit comme sous Windows
  (`ctrl-b`, « Ctrl+Maj+P ») ; `keys::binding` et `keys::label` posent Cmd et les symboles du
  système (« ⇧⌘P ») sous macOS, sauf Ctrl+Tab, Ctrl+`, Ctrl+G et Ctrl+Espace, gardés comme dans
  VS Code. Toute nouvelle liaison ou tout nouveau libellé passe par ce module. Les claviers
  AZERTY Apple y sont reconnus (`azerty_digit_row`).
- **Harness** sur macOS. Voir [orcharness en développement](#orcharness-en-développement)
  et l’installation manuelle ci-dessus.

## Pilotage par un agent (mcp-app-desktop)

Un agent (Claude Code, Codex) peut lancer l'app, lire sa fenêtre, cliquer, taper et la capturer
par le serveur MCP [mcp-app-desktop](https://github.com/dev-toolings/mcp-app-desktop), déclaré
dans `.mcp.json` (le binaire `mcp-app-desktop` doit être dans le `PATH`).

- La feature `automation` d'`inser-app` embarque le pont `gpui-mcp-app-desktop`
  (`tools/gpui-mcp-app-desktop`, repris du dépôt du serveur et aligné sur le GPUI de
  gpui-kit 0.12). Il est inerte sans `MCP_APP_DESKTOP_BRIDGE_PORT`, que le serveur pose, ou
  `MCP_APP_DESKTOP_BRIDGE_FILE`, que pose `make dev`. Il n'entre jamais dans les installateurs,
  et refuse de s'ouvrir en release.
- **L'app de `make dev`** : `attach` avec `project` = ce dossier (avec un serveur plus ancien :
  `bridge_file` = `target/mcp-app-desktop.json`). L'adresse et le jeton du pont sont dans ce
  fichier, lisible de ce seul compte, et restent les mêmes à chaque relance : la session suit. La
  fenêtre s'ouvre comme d'habitude. C'est la vraie app, avec les vraies sessions : `stop` ne fait
  que se détacher. `make dev AUTOMATION=0` s'en passe.
- Lancement par l'agent : `launch` avec la commande
  `cargo run -p inser-app --features automation`, `CARGO_TARGET_DIR=target/automation` (la
  feature change les options de GPUI : un dossier à part évite de disputer celui de
  `make dev`), `INSER_DATA_DIR=${MCP_APP_DESKTOP_PROFILE_DIR}/data` et
  `ORCHARNESS_KERNEL_DATA=${MCP_APP_DESKTOP_PROFILE_DIR}/orcharness`,
  `ORCHARNESS_BASH_DATA=${MCP_APP_DESKTOP_PROFILE_DIR}/orcharness-bash`,
  `TERMORCHARNESS_DATA=${MCP_APP_DESKTOP_PROFILE_DIR}/harness` (dossiers jetables distincts pour
  chaque noyau, sans toucher aux sessions d'orcli). Pour suivre les modifications, la même commande derrière
  `watchexec --restart` : la session se rattache à chaque relance.
- Pilotée, la fenêtre s'ouvre sans prendre le focus. Le pont GPUI sait lire, cliquer, saisir
  et capturer dans la fenêtre ciblée. Pour vérifier une petite fenêtre, passer
  `INSER_AUTOMATION_WINDOW_SIZE=720x480` à `launch`. Cette option en pixels logiques
  est ignorée hors pilotage. La taille par défaut reste 1280 × 800.
- [Les scénarios de recette](../e2e/README.md) lancent une seule instance à la fois et vérifient
  sa fermeture avant de continuer. Utiliser `bun test ./e2e/run.test.ts` pour contrôler le
  lanceur sans créer de fenêtre. Chaque scénario a son propre profil. En mode réel, la commande
  `harness_test_profile` vérifie le dossier ouvert par le daemon avant le premier tour et à
  chaque relance. Le binaire de recette bloque tout envoi si cette preuve manque ou change.
- Commandes de l'outil `invoke` (`crates/inser-app/src/automation.rs`) :
  `harness_install_package { "path": … }` (comme « Installer un paquet… », sans le sélecteur
  de fichiers du système), `harness_remove_package`, `harness_package_job` (leur état).
- Le pont lit l'arbre d'accessibilité : seul un élément qui a un `.id(…)`, un `.role(…)` et,
  si son texte n'est pas son nom, un `.aria_label(…)` apparaît dans un snapshot. Tout
  nouveau contrôle fait main doit les poser (`IconButton` et les widgets partagés le font).

## Installateurs

`make package` construit l'exécutable optimisé puis, avec `cargo-packager` (installé à la
première fois, toolchain stable ; NSIS et WiX sont téléchargés par l'outil), les deux
installateurs du bundle Tauri d'origine : `target\packager\inser_<version>_x64-setup.exe` (NSIS,
installation par utilisateur) et `target\packager\inser_<version>_x64_en-US.msi` (WiX). Même nom
de produit (`Inser`), même identifiant (`dev.inser.app`), même version, icône
`assets\icons\icon.ico`. Configuration : `packaging\Packager.toml` (la version y est à reporter
avec celle du workspace).

## Reprise des données de l'app Tauri

L'app Tauri gardait ses préférences d'interface dans le `localStorage` de WebView2
(`%LOCALAPPDATA%\dev.inser.app\EBWebView\Default\Local Storage\leveldb`). Au premier
lancement natif, `inser_migrate::import_tauri_data` en lit une **copie** (l'original n'est jamais
ouvert ni modifié) et écrit, sans jamais remplacer un fichier existant :

| Clé `localStorage` | Fichier natif |
|---|---|
| `inser.appearance` | `<données>\appearance.json` |
| `inser.agents.catalog`, `.projects`, `.screen`, `.usagePage`, `.taskDefaults`, `.hiddenModels` | `<données>\agents\<clé>.json` |
| autres clés `inser.*` (`inser.settings`, `inser.mode`, `inser.ssh.recents`) | archivées telles quelles dans `<données>\tauri-local-storage.json` |

Les clés du harness simulé (`inser.harness`, `inser.mock.*`) sont ignorées. Les brouillons et la
file du compositeur (IndexedDB `inser.compose`, valeurs sérialisées par V8) ne sont pas repris.
Le repère `<données>\tauri-import.json` (compte rendu compris) empêche une seconde reprise ; le
supprimer la relance. Essai sans toucher aux vraies données :
`cargo run -p inser-migrate --example tauri_import -- <EBWebView\Default> <dossier de test>`.

## Vérifications

Depuis la racine, `make check-mvp` lance les tests Rust du workspace avec le harness
simulé et les tests Bun des scripts de distribution et de recette. Les dépôts et les
services de publication sont simulés ou temporaires.

Pour rejouer uniquement les conflits de l’éditeur, utiliser
`cargo test --locked -p inser-editor --lib tests_conflicts`. Les fenêtres GPUI hors
écran utilisent des fichiers temporaires. Les tests actionnent **Comparer**, **Ouvrir
le fichier**, **Garder ma version** et **Recharger depuis le disque**, puis contrôlent
les octets écrits et le texte du document.

Sur Mac Apple Silicon, `make check-kernel` télécharge le Kernel épinglé, le vérifie et
le démarre dans un profil temporaire. Un programme local déterministe tient le rôle
du CLI Codex, sans compte utilisateur. La recette vérifie une écriture en Auto,
l’accord et le refus sur un fichier protégé de test, une modification extérieure,
l’arrêt, le refus du relais sur un autre compte ou à quota épuisé, la reprise avec
une clé d’idempotence répétée, puis les sessions après redémarrage. Cette recette
ne valide ni une connexion à un fournisseur ni la facturation.

```powershell
cargo test --workspace
cargo clippy --workspace --all-targets
```

## Organisation

| Crate | Rôle |
|---|---|
| `inser-core` | Backend sans Tauri : fichiers, recherche, PTY, watch, Git, SSH (russh), LSP, base SQLite, paquets et daemon du harness (orcharness, et paquets historiques). API : `crates/inser-core/API.md`. |
| `inser-migrate` | Reprise unique des données de l'app Tauri (`localStorage` de WebView2) au premier lancement. |
| `inser-ui` | Tokens (`theme.css` à l'identique, 3 thèmes × 8 accents), apparence, polices, primitives, contrats entre fonctionnalités. |
| `inser-app` | Binaire `inser` : coquille (barres, panneaux, modes) et assemblage. |
| `inser-editor` | Workspace, groupes d'éditeurs, onglets, éditeur de code (tree-sitter), diff, explorateur, aperçu Markdown, accueil. |
| `inser-lsp` | Client LSP, diagnostics, Problèmes, Références, état du serveur. |
| `inser-workbench` | Recherche, Git, palette et ouverture rapide, réglages Editor, usage CPU/RAM, menus. |
| `inser-terminal` | Terminal natif (`alacritty_terminal`) et ses onglets. |
| `inser-remote` | Remote SSH : hôtes, connexion, dialogues, choix du dossier, état des machines. |
| `inser-agents` | Mode Agents — modèle : protocole du harness (RPC 4 d'orcharness, RPC 1 et 2 historiques), client, stores, logique. `MODEL.md`. |
| `inser-agents-ui` | Mode Agents — kit, fil de session, composer, revue. `API.md`. |
| `inser-agents-settings` | Mode Agents — pages de réglages. |
| `inser-agents-shell` | Mode Agents — vue racine, board, barre latérale, palette, dialogues, barre de titre. `API.md`. |

Règles de développement : `CONTRACTS.md`. Chaque crate de fonctionnalité a un exemple autonome
(`cargo run -p <crate> --example <nom>`).

## Avis de tiers

Polices Geist et Geist Mono hors macOS (OFL, `assets/fonts/Geist-OFL.txt`), icônes Lucide (via gpui-kit),
icônes Material Icon Theme (`assets/file-icons/`), logos des fournisseurs (`assets/llm/`).
Le fil du mode Agents reprend le style de T3 Code (MIT) : voir `THIRD_PARTY_NOTICES.md`.
