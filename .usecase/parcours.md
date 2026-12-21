# Parcours transversaux · Inser

[Campagne de recette](README.md) · [Périmètre du produit](../PRODUCT.md) · [Guide](../README.md) · [Anciens tickets](../docs/reviews/2026-12-15-revue-opentrack-inser.md)

Chaque ligne précise les cibles à éprouver, les gestes et l’observation requise. Le registre crée une entrée par couple parcours et cible. Une exigence d’un ticket ouvert peut encore échouer sur la branche de départ. Conserver cette première preuve et rejouer sur la candidate corrigée.

## Préparer le terrain

Utiliser des profils jetables et des projets fictifs A et B portant des noms proches, un troisième projet sans dépôt, une copie de travail Git locale avec deux branches et un dossier distant de recette autorisé. Prévoir des textes UTF-8 avec accents, emoji et fins de ligne distinctes, un fichier binaire, un fichier de taille élevée, un dossier sans écriture et un lien symbolique quand la cible le permet. Calculer les empreintes des fichiers témoins avant et après. Conserver une copie immuable de chaque état initial.

Les tests de panne portent uniquement sur des copies et des services de test isolés. Le poste principal, ses profils, ses clés, ses dépôts de travail et son réseau restent hors du périmètre de la campagne. N’exécuter aucune publication. Le numéro indiqué dans la dernière colonne renvoie aux tickets historiques DEV-INS du projet.

## Ouverture, préférences et données

| Cas | Cibles | Préparer et jouer | Vérifier | Ticket |
|---|---|---|---|---|
| APP-01 | Mac, Windows | Lancer sur profil vierge, annuler le premier choix de dossier, ouvrir A, passer en Agents et revenir dans Editor. | L’accueil répond, le bon dossier reste actif et aucun agent ne démarre sur simple changement de mode. | — |
| APP-02 | Mac, Windows | Passer de l’anglais au français puis revenir après relance. Renommer un fichier témoin et rechercher une commande. | Les libellés, erreurs et raccourcis des deux modes suivent la langue. Les chemins, les contenus et les identifiants restent inchangés. | 16 |
| APP-03 | Mac, Windows | Passer de Classique à Studio pendant une session, modifier la taille du texte aux deux extrêmes, relancer et revenir. | Les choix persistent sans perdre texte, sélection ni fil. Les tailles propres à l’éditeur et au terminal restent indépendantes. | — |
| APP-04 | Mac, Windows | Tester petite fenêtre et grand écran, thème sombre et clair, focus clavier et ouverture puis fermeture d’un dialogue en contexte. | Aucun bouton indispensable hors cadre. Le focus revient à l’élément d’origine. Un état n’est jamais signalé uniquement par une couleur. | — |
| APP-05 | Mac, Windows | Ajouter A et B à un workspace nommé, réordonner les racines, fermer puis déplacer B avant réouverture. | A fonctionne pendant que B est déclaré introuvable. Localiser B restaure les bons onglets, l’ordre et la disposition. | — |
| APP-06 | Mac, Windows | Charger sur deux copies une base SQLite illisible et une base d’une version future. Relancer deux fois. | La base d’origine est mise de côté sans écrasement. La reprise reste compréhensible et le second lancement n’aggrave pas la perte. | — |
| APP-07 | Windows | Importer deux fois une copie Tauri synthétique avec une préférence native déjà présente et une entrée malformée. | Le fichier natif préexistant gagne. Aucun doublon, aucune modification de la source. Les exclusions et erreurs sont signalées dans le compte rendu. | — |

## Édition et navigation

| Cas | Cibles | Préparer et jouer | Vérifier | Ticket |
|---|---|---|---|---|
| EDT-01 | Mac, Windows | Créer, renommer puis rouvrir dans l’explorateur un fichier accentué dans A. Essayer de le renommer vers un nom existant. | L’onglet et le fil d’Ariane suivent la bonne cible. Aucun fichier existant n’est écrasé par surprise. | — |
| EDT-02 | Mac, Windows | Modifier du texte Unicode dans un fichier CRLF, annuler, rétablir, enregistrer et rouvrir. Refaire en LF. | Le contenu et les fins de ligne concordent avec les octets attendus. L’état modifié disparaît après écriture effective. | — |
| EDT-03 | Mac, Windows | Modifier un fichier ouvert dans l’éditeur puis sur disque. Comparer, garder la version saisie, modifier encore sur disque avant la prochaine sauvegarde. | Le diff est en lecture seule. La seconde modification externe est détectée. Aucune sauvegarde aveugle. Tester aussi le rechargement explicite. | — |
| EDT-04 | Mac, Windows | Enregistrer sur une cible devenue indisponible ou en lecture seule, annuler la fermeture puis rétablir le droit de la copie. | L’erreur explique la cible, le brouillon reste modifié et le nouvel enregistrement réussit sans perte. | — |
| EDT-05 | Mac, Windows | Ouvrir un binaire puis un gros texte, annuler une lecture et choisir un autre fichier pendant son chargement. | L’application reste utilisable, explicite ses limites et ne remplace jamais le dernier onglet par la réponse tardive. | — |
| EDT-06 | Mac, Windows | Afficher un fichier dans deux groupes, modifier depuis l’un, déplacer un onglet puis fermer une seule vue. | Le texte est partagé, le curseur et le défilement restent propres à chaque vue. La fermeture de la dernière vue modifiée demande un choix. | — |
| EDT-07 | Mac, Windows | Chercher un nom commun à deux racines, ouvrir la palette, faire une recherche regex invalide puis une recherche valide, changer de requête pendant le calcul. | Les résultats indiquent la racine, la ligne et le fichier corrects. L’erreur est récupérable et les réponses obsolètes sont écartées. | — |
| EDT-08 | Mac, Windows | Modifier le Markdown sans sauver, ouvrir l’aperçu à côté avec texte HTML, image et lien local, puis renommer la source. | L’aperçu suit la bonne source et reste passif. Aucun contenu externe n’est chargé ou exécuté. | — |
| EDT-09 | Mac, Windows | Ouvrir Makefile, GNUmakefile et un fichier .mk. Indenter une recette puis rouvrir un autre type de fichier. | La coloration et les tabulations sont adaptées aux recettes. Les réglages des autres fichiers n’ont pas changé. | — |

## Git et terminal

| Cas | Cibles | Préparer et jouer | Vérifier | Ticket |
|---|---|---|---|---|
| GIT-01 | Mac, Windows | Sur deux dépôts de test homonymes, indexer puis désindexer un fichier modifié et comparer le diff à l’index. | Le statut et le contenu concordent avec le dépôt choisi. B ne change jamais lors d’une action sur A. | — |
| GIT-02 | Mac, Windows | Préparer un abandon sur la copie A, modifier le fichier ou changer de dépôt avant confirmation. Annuler ensuite. | L’ancienne confirmation est caduque. Les fichiers restent intacts et la nouvelle prévisualisation vise la bonne révision. | — |
| GIT-03 | Mac, Windows | Simuler une branche sans amont et deux destinations identiques d’apparence. Préparer une publication et s’arrêter à la confirmation. | Choix explicite du dépôt et de la branche. Aucune écriture distante. Le refus conserve le travail local. | — |
| GIT-04 | Mac, Windows | Utiliser le double de transport pour simuler succès, refus de mise à jour, perte de réponse et conflit pendant une synchronisation. | Le reçu ou la relecture distingue un effet acquis du résultat inconnu. Pas de second effet automatique ni d’écrasement de changements locaux. | — |
| GIT-05 | Mac, Windows | Observer un changement de branche et un conflit préparés dans une fixture pendant que le diff est ouvert. | La vue signale le nouvel état, invalide les actions périmées, permet de relire sans modifier le contenu. | — |
| PTY-01 | Mac, Windows | Ouvrir deux terminaux dans des racines distinctes, afficher leurs chemins et du texte accentué, redimensionner pendant une sortie longue. | Le chemin et la sortie appartiennent à chaque terminal. Le défilement et l’affichage restent exploitables. | — |
| PTY-02 | Mac, Windows | Quitter le shell de test normalement puis fermer le panneau et restaurer le workspace. | La fermeture ne termine aucun processus étranger et la reprise ouvre un nouveau shell au bon endroit, sans rejouer la dernière commande. | — |

## Langages et travail distant

| Cas | Cibles | Préparer et jouer | Vérifier | Ticket |
|---|---|---|---|---|
| LSP-01 | Mac, Windows | Sur serveur de langage de test, modifier une ligne contenant un emoji avant un diagnostic, demander complétion, définition et références. | Les positions correspondent au texte courant. La navigation et le panneau Problèmes visent le bon fichier. | — |
| LSP-02 | Mac, Windows | Demander un renommage multi-fichier puis modifier un document avant la réponse. Rejouer avec les versions actualisées. | Le lot périmé est refusé sans demi-modification. Le lot valide modifie uniquement les documents vérifiables. | — |
| LSP-03 | Mac, Windows | Simuler serveur absent puis arrêts répétés. Réactiver le serveur de test et relancer explicitement. | État discret quand il est absent, reprises bornées, diagnostic après épuisement et récupération sans redémarrage de l’application. | — |
| SSH-01 | Mac, Windows | Ouvrir deux dossiers d’un hôte de recette préautorisé et un dossier local. Naviguer et rechercher un fichier du même nom. | Chaque résultat indique sa machine. La session distante est partagée comme prévu et aucun travail distant ne bascule localement. | — |
| SSH-02 | Mac, Windows | Sur un double SFTP, changer le fichier entre lecture et sauvegarde puis refuser le renommage atomique. | Le conflit ou le refus est signalé, le fichier distant reste intact et le texte local est récupérable. | — |
| SSH-03 | Mac, Windows | Couper la connexion du seul double de test lors d’une modification puis reconnecter après une modification distante concurrente. | Les onglets restent présents, les autres racines fonctionnent et la cible est revérifiée avant reprise. | — |
| SSH-04 | Mac, Windows | Sur service de recette contrôlé, vérifier terminal, Git et LSP du dossier distant puis retirer ce dossier du workspace. | Les processus de test sont attachés à la bonne machine et libérés à la fin. Les terminaux et travaux locaux restent disponibles. | — |

## Agents et décisions

| Cas | Cibles | Préparer et jouer | Vérifier | Ticket |
|---|---|---|---|---|
| AGT-01 | Mac, Windows | Préparer un projet et choisir moteur, compte, modèle et permission. Retirer une capacité avant envoi. | Le départ se fait uniquement avec une configuration compatible. En cas de refus, la consigne est conservée et la raison est visible. | — |
| AGT-02 | Mac, Windows | Sur copie de dépôt, comparer le travail dans le dossier et dans un worktree. Provoquer un refus sur un dépôt sans révision. | Les changements visent la racine promise. Le refus ne bascule pas vers un autre mode et ne perd pas le texte. | — |
| AGT-03 | Mac, Windows | Envoyer deux consignes en file pendant un tour, arrêter puis reprendre. Couper la réponse juste après admission. | Le journal permet de distinguer les tours. La consigne incertaine n’est pas renvoyée sans réconciliation. | — |
| AGT-04 | Mac, Windows | Ouvrir deux tâches, répondre à une question sur A et refuser une demande sur B depuis le Board. Retrouver les deux dans la palette. | Une seule réponse par tâche. Les compteurs, le fil et le Board convergent, sans valider la demande d’une autre tâche. | — |
| AGT-05 | Mac, Windows | Préparer une écriture dans une fixture, modifier la cible pendant l’aperçu puis accepter. Refaire avec refus et accord ponctuel. | L’accord périmé n’écrit rien. Le refus préserve les octets et seul l’accord valide produit une écriture sur la cible attendue. | — |
| AGT-06 | Mac, Windows | Ajouter une image et un fichier, retirer une pièce, rendre l’autre indisponible puis relancer le brouillon. | L’écran distingue contenu manquant et prêt à envoyer. Aucun envoi silencieusement incomplet. Les pièces ne changent pas de session. | — |
| AGT-07 | Mac, Windows | Ajouter une remarque depuis un diff, modifier le fichier puis rouvrir le projet et la conversation annexe. | La remarque reste un brouillon privé attaché à la bonne révision. Aucune publication ou confusion avec le fil principal. | — |
| AGT-08 | Mac, Windows | Détacher une session, modifier la fiche, changer de fenêtre, ramener la session puis fermer une vue secondaire. | La même session conserve ses choix, son brouillon et ses actions. Le journal ne montre aucun départ en double. | — |
| AGT-09 | Mac, Windows | Simuler quota épuisé, modèle absent, compte déconnecté puis changement de compte avant confirmation. | Le refus est expliqué, une nouvelle cible exige accord et la consommation correspond au compte et à la période actifs. | — |
| AGT-10 | Mac, Windows | Archiver puis restaurer une session de test. Sur plusieurs sessions, annuler une suppression et simuler une réussite partielle. | L’annulation conserve tout. En cas d’échec partiel, seuls les éléments confirmés disparaissent et les autres restent récupérables. | — |

## Harness, contrats et passage de version

| Cas | Cibles | Préparer et jouer | Vérifier | Ticket |
|---|---|---|---|---|
| HAR-01 | Mac, Windows | Simuler inventaire absent, lecture du budget seule puis assemblage absent. Rejouer sur les protocoles compatibles. | Aucune action retirée ou écriture non annoncée. Les aides n’encouragent pas une commande obsolète. | 7 |
| HAR-02 | Mac, Windows | Sur mission activée, faire évoluer la révision du plan, répéter un événement puis couper après une décision. Refaire option désactivée. | Les nœuds et alertes suivent la révision courante. Une seule décision, aucune opération proposée sans capacité. | 8 |
| HAR-03 | Mac, Windows | Sur profils neufs et historiques, changer de canal, relancer hors ligne et rapprocher les preuves des sept sous-tickets du portage. | La famille choisie et les sessions restent stables. Le parent ne peut être soldé qu’avec les preuves de ses sept enfants. | 9 |
| HAR-04 | Mac, Windows | Fournir au lanceur un dossier de données correct puis absent, tardif, hors du scénario ou commun aux deux daemons. Refaire après relance. | Valider le chemin effectif avant envoi. Zéro tour sur mauvais profil et aucune écriture dans un profil de l’utilisateur. | 10 |
| HAR-05 | Mac, Windows | Comparer les contrats générés des versions cibles et les RPC réellement transmis. Alterner les doubles RPC 4 et 2, puis omettre l’inventaire. | Les commandes internes sont traduites. Aucune capacité supposée. Un fichier de contrat absent ou zéro test sélectionné est signalé. | 11 |
| HAR-06 | Mac, Windows | Préparer un paquet de test à manifeste RPC 4 dont le binaire indique 2, puis un exécutable sans réponse, une archive tronquée et un paquet valide. | Chaque candidat invalide est refusé avant activation dans un délai borné. Le paquet précédent reste utilisable. Vérifier aussi l’activation valide. | 12 |
| HAR-07 | Mac, Windows | Copier un profil historique de recette puis simuler coexistence, verrou occupé, import interrompu et reprise explicitement acceptée. | La source reste intacte, les données admissibles ne sont reprises qu’une fois et le compte rendu liste les limites et le repli. | 13 |
| HAR-08 | Mac, Windows | Observer les noms et descendants de processus avec les deux générations, les réglages MCP, les drapeaux et un ancien journal. | Les acteurs du harness sont correctement attribués, un processus indépendant reste distinct et les alias compatibles ne trompent pas l’interface. | 14 |
| HAR-09 | Mac, Windows | Installer sur profil neuf, changer de version puis simuler interruption, lancement impossible et choix manuel plus récent. Essayer Stable et Dernière. | Respect de la cible, de la version et du choix manuel. Le paquet sain et les données restent récupérables. Sur Mac, vérifier les deux exécutables. | 15 |
| HAR-10 | Mac, Windows | Relire les libellés, aides et variables des deux générations. Rejouer M05 et D01 sur un environnement réel autorisé. | Aucun nom périmé dans l’interface ou les consignes, les exceptions de compatibilité sont justifiées et les deux scénarios ont une preuve. | 16 |
| HAR-11 | Mac, Ubuntu | Avec le même commit d’Orcharness, démarrer Bash, puis Kernel, puis Bash. Comparer versions, profils, capacités communes, reprise du fil et rupture de la passerelle. | Les deux exécutables viennent du paquet attendu. Le Kernel sert les réglages. L’absence de service est explicite et aucun tour ne change de destinataire. Sur Ubuntu valider uniquement le harness. | 15 |

## Installation, distribution et mise à jour de l’application

| Cas | Cibles | Préparer et jouer | Vérifier | Ticket |
|---|---|---|---|---|
| REL-01 | Mac | Sur une candidate signée déjà disponible, vérifier provenance, signature, notarisation, ticket agrafé, première ouverture et conservation des permissions après mise à jour. | Conserver la preuve système. Une signature ad hoc ou un bundle lancé localement ne valide pas la distribution. | 1 |
| REL-02 | Mac | Tester l’installeur en une commande sur machine de recette vierge, le relancer puis simuler une source invalide. | Une seule installation au bon emplacement. L’échec préserve l’existant. Ne pas exécuter de script externe non vérifié. | 2 |
| REL-03 | Mac | Vérifier une recherche manuelle avec canal vide, cible absente, version identique, version plus récente et réseau indisponible. | Les cinq réponses sont distinguables. Aucune mention « À jour » pour un canal ou une cible absente. | 3 |
| REL-04 | Mac | Rejouer la procédure sur deux volumes jetables de RELEASE.md avec départ sain, mauvais marqueur puis espace insuffisant, sans remplir le disque hôte. | Signature et relance vérifiées. Restauration ou maintien de la candidate saine, diagnostic en cas d’échec et aucun verrou résiduel. | 4 |
| REL-05 | Mac | Chronométrer la disponibilité à partir d’une publication déjà autorisée ou d’une source de test à cache contrôlé. Distinguer les deux preuves. | Consigner l’attente réelle et la réponse manuelle. Vérifier le seuil du ticket ou l’explication de la propagation. Une simulation ne prouve pas le délai public. | 5 |
| REL-06 | Mac | Extraire la candidate, contrôler les tailles d’icône, la version du bundle, l’affichage Finder et la signature après extraction. | Les tailles Retina, la version attendue et l’intégrité sont vérifiées sur le même artefact. | 6 |
| REL-07 | Windows | Sur machine de test, installer puis relancer la candidate Windows, mettre à jour et retirer uniquement l’instance de recette. | Le bon exécutable démarre, les dossiers de données sont identifiés et les données préservées prévues restent disponibles après réinstallation. | — |

## Contrôles finaux

| Cas | Cibles | Préparer et jouer | Vérifier | Ticket |
|---|---|---|---|---|
| FIN-01 | Mac, Windows | Sur la même candidate, enchaîner ouverture du projet, édition, test local, consigne Agents, lecture du diff, retour dans Editor et relance. | Les fichiers et la session relus concordent avec les effets autorisés et le nombre de tours attendu. | — |
| FIN-02 | Mac, Windows | Répéter une série d’ouvertures et fermetures avec terminal, session détachée et recherche. Observer temps, mémoire et processus sur la référence puis la candidate. | Mesures comparables, causes des écarts documentées et aucun processus de test oublié. Vérifier les seuils existants des tickets et scénarios. | — |
