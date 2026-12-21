# Recette · Passer au vert sur Mac et solder la dette

[Spécification](spec.md) · [Plan](plan.md) · [Tâches](tasks.md) · [Contrats amont proposés](contracts/amont-orcharness.md)

## Préparer un essai isolé

- Profil inser jetable, dossiers `ORCHARNESS_KERNEL_DATA` et `ORCHARNESS_BASH_DATA` distincts, paquet choisi par `INSER_HARNESS_PACKAGE` quand un Kernel candidat est en jeu.
- Dépôts Git jetables, serveurs témoins locaux, comptes d’essai seulement. Aucun compte personnel, aucun historique réel dans les captures.
- Relever avant chaque US : commit d’inser, source et version du paquet, `harness_status`, méthodes annoncées et options du profil.
- Une publication, un commentaire GitHub ou une release ne part que sur demande explicite au moment de l’essai.

## Contrôles communs

Depuis la racine du dépôt. Vérifier le nombre de tests sélectionnés : un filtre vide ne valide rien.

```sh
make check-mvp
cargo clippy --workspace --all-targets
make check-kernel
```

Les scénarios GPUI se jouent sous `--features automation` avec `INSER_HARNESS=mock` pour les preuves sur double, puis sans `INSER_HARNESS` sur un paquet réel pour la preuve de clôture.

## Grille de preuve

| US | Preuve sur double (étape) | Preuve réelle exigée pour la clôture | FR et EN |
|---|---|---|---|
| [US49](spec.md#us49) | Tests Bun d’`install.sh` | Bundles signés et notarisés, second Mac | Oui |
| [US50](spec.md#us50) | — | Dix passes de `check-mvp` sous charge | Non |
| [US51](spec.md#us51) | Harness simulé, confirmation à l’écran | Optionnelle : relais entre deux comptes d’essai | Oui |
| [US52](spec.md#us52) | Double annonçant `oldPath` | Clavier sur app réelle, Kernel candidat pour l’ancien chemin | Oui |
| [US53](spec.md#us53) | Hôte de fixture | Kernel réel et processus réels | Oui |
| [US54](spec.md#us54) | Double à jeton | Kernel candidat servant AMONT-4 | Oui |
| [US55](spec.md#us55) | Sources simulées, enregistreur d’avis | Comptes GitHub et Linear d’essai, avis macOS | Oui |
| [US56](spec.md#us56) | Double de publication | Push et PR réels sur dépôts d’essai | Oui |
| [US57](spec.md#us57) | Banc synthétique | `simctl` et `adb` réels | Oui |
| [US58](spec.md#us58) | Double exclusif | Kernel candidat servant AMONT-2 | Oui |
| [US59](spec.md#us59) | Double déclarant la reprise | Kernel candidat et moteurs réels | Oui |
| [US60](spec.md#us60) | `double.rs` des racines | Kernel candidat servant AMONT-1 | Oui |
| [US61](spec.md#us61) | Double strict | Kernel candidat servant AMONT-5 et service réel | Oui |
| [US62](spec.md#us62) | Double en mémoire et banc | Deux Mac réels | Oui |
| [US63](spec.md#us63) | Démonstration de mission simulée | Kernel candidat servant AMONT-8 | Oui |
| [US64](spec.md#us64) | Test du nettoyage | Deux versions publiées sur canal de test | Oui |
| [US65](spec.md#us65) | — | Service réel tué et relancé | Oui |
| [US66](spec.md#us66) | Double de forge | PR d’essai réelle | Oui |
| [US67](spec.md#us67) | — | Contrôle rejoué sur le commit | Oui (écran) |

Une ligne sans sa preuve réelle reste « non vérifiée ». La preuve sur double se note comme une étape, jamais comme une clôture.

<a id="us49"></a>

### [US49 · Installer une version signée et notarisée](spec.md#us49)

Suivre la [recette Developer ID](../../../recette-developer-id.md) de bout en bout. Ajouter un essai avec une archive altérée et vérifier que l’inser installé reste lancé et inchangé.

[AC-49.1 à .3 et SC-049](spec.md#us49) · [T257 à T260](tasks.md#us49)

<a id="us50"></a>

### [US50 · Rendre la suite de tests stable sous charge](spec.md#us50)

Lancer `make check-mvp` dix fois pendant une compilation release en parallèle. Compter les échecs et les tentatives écartées. Rejouer vingt fois la suite d’inser-agents pour le journal de publication.

[AC-50.1 à .3 et SC-050](spec.md#us50) · [T261 à T264](tasks.md#us50)

<a id="us51"></a>

### [US51 · Confirmer un relais jusqu’au nouveau fil](spec.md#us51)

Deux messages en file, quota simulé épuisé sur A. Confirmer vers B, puis rejouer avec un tour en cours et avec une admission perdue. Vérifier un seul envoi par confirmation.

[AC-51.1 à .3 et SC-051](spec.md#us51) · [T265 à T267](tasks.md#us51)

<a id="us52"></a>

### [US52 · Remarques au clavier et fichier renommé](spec.md#us52)

Créer trois notes et un renommage. Tout faire au clavier seul. Rejouer l’annotation du côté avant avec et sans annonce de l’ancien chemin.

[AC-52.1 à .3 et SC-052](spec.md#us52) · [T268 à T271](tasks.md#us52)

<a id="us53"></a>

### [US53 · Actions de projet sur de vrais processus](spec.md#us53)

Projet témoin avec `.inser/actions.json` et un serveur local. Deux worktrees, lancement et arrêt ciblés, puis fermeture de l’app au moment du déclencheur de création. Contrôler les processus restants avec `ps` après chaque étape.

[AC-53.1 à .3 et SC-053](spec.md#us53) · [T272 à T275](tasks.md#us53)

<a id="us54"></a>

### [US54 · Libérer une copie revérifiée par l’hôte](spec.md#us54)

Une copie propre, une copie modifiée après l’aperçu, un dossier direct. Relever `git worktree list` avant et après. Rejouer sur 0.6.1 et 0.6.8 pour vérifier qu’aucun appel ne part.

[AC-54.1 à .3 et SC-054](spec.md#us54) · [T276 à T278](tasks.md#us54)

<a id="us55"></a>

### [US55 · Vrais tickets et vrais avis système](spec.md#us55)

Un ticket GitHub et une tâche Linear d’essai. Relire le ticket distant avant et après la délégation. Autoriser puis refuser les notifications d’inser dans Réglages Système et rejouer une permission et une échéance.

[AC-55.1 à .3 et SC-055](spec.md#us55) · [T279 à T282](tasks.md#us55)

<a id="us56"></a>

### [US56 · Publier une vraie PR en brouillon](spec.md#us56)

Dépôt d’essai, profil jetable avec `changes.publish` activé par le propriétaire. Publier, couper le réseau après le push, reprendre la seule création de PR. Vérifier l’état par `gh pr view --json isDraft,headRefOid`. Compléter la matrice US14 en public EN et privé FR.

[AC-56.1 à .3 et SC-056](spec.md#us56) · [T283 à T286](tasks.md#us56)

<a id="us57"></a>

### [US57 · Vrai simulateur et vrai émulateur](spec.md#us57)

Deux sessions, un simulateur iOS et un émulateur Android éteints au départ, plus un simulateur démarré à la main. Relever `simctl list devices --json` et `adb devices` avant et après. Déplacer l’horloge pendant une libération sur le banc de test.

[AC-57.1 à .3 et SC-057](spec.md#us57) · [T287 à T290](tasks.md#us57)

<a id="us58"></a>

### [US58 · Annuler et rétablir sur le vrai Kernel](spec.md#us58)

Trois tours et un brouillon non envoyé. Annuler puis rétablir, comparer l’ordre et l’empreinte des fichiers. Accepter un tour depuis une autre fenêtre avant de confirmer une annulation.

[AC-58.1 à .3 et SC-058](spec.md#us58) · [T291 à T293](tasks.md#us58)

<a id="us59"></a>

### [US59 · Reprendre nativement une conversation importée](spec.md#us59)

Deux conversations Codex et une Claude, créées sur les comptes d’essai. Calculer leur empreinte, importer, reprendre, puis recalculer. Essayer la reprise depuis un autre compte.

[AC-59.1 à .3 et SC-059](spec.md#us59) · [T294 à T296](tasks.md#us59)

<a id="us60"></a>

### [US60 · Session multi-dépôt attribuée par racine](spec.md#us60)

Deux dépôts avec `src/index.rs`, fournis par la voie de recette sous `automation`. Approuver seulement le premier changement. Relever `git status` des deux dépôts avant et après. Rejouer sur 0.6.1 et 0.6.8 pour le refus.

[AC-60.1 à .3 et SC-060](spec.md#us60) · [T297 à T300](tasks.md#us60)

<a id="us61"></a>

### [US61 · Programmer sur l’hôte réel](spec.md#us61)

Règle toutes les cinq minutes, interface fermée. Arrêter le service pendant une admission. Lire le journal des occurrences et compter les tours réellement démarrés.

[AC-61.1 à .3 et SC-061](spec.md#us61) · [T301 à T303](tasks.md#us61)

<a id="us62"></a>

### [US62 · Rattacher un hôte distant réel](spec.md#us62)

Deux Mac avec des projets homonymes. Poursuivre depuis A un fil de B, couper le réseau pendant un envoi, révoquer A. Vérifier sur B que les dossiers et processus n’ont pas bougé.

[AC-62.1 à .3 et SC-062](spec.md#us62) · [T304 à T307](tasks.md#us62)

<a id="us63"></a>

### [US63 · Missions : canal client et contrat parent](spec.md#us63)

Profil jetable avec l’option `missions` activée par le propriétaire. Approuver une révision, puis tenter une seconde approbation depuis une autre fenêtre. Ouvrir l’onglet Mission sur 0.6.1 et 0.6.8.

[AC-63.1 à .3 et SC-063](spec.md#us63) · [T308 à T310](tasks.md#us63)

<a id="us64"></a>

### [US64 · Mise à jour propre sur un vrai paquet](spec.md#us64)

Canal de test isolé dans un dossier temporaire. Trois mises à jour successives, dont une en échec provoqué. Lister le dossier de mise à jour après chacune.

[AC-64.1 à .3 et SC-064](spec.md#us64) · [T311 à T314](tasks.md#us64)

<a id="us65"></a>

### [US65 · Génération du propriétaire publiée](spec.md#us65)

Un écrivain et un lecteur rattachés au service. Tuer puis relancer le propriétaire cinq fois. Couper seulement le socket une fois. Vérifier l’état affiché par chaque fenêtre.

[AC-65.1 à .3 et SC-065](spec.md#us65) · [T315 à T317](tasks.md#us65)

<a id="us66"></a>

### [US66 · Squash : tête changée et titre long](spec.md#us66)

PR d’essai avec un titre de 300 caractères. Ouvrir le récapitulatif en petite fenêtre, pousser un commit depuis un autre poste, couper le réseau.

[AC-66.1 à .3 et SC-066](spec.md#us66) · [T318 à T320](tasks.md#us66)

<a id="us67"></a>

### [US67 · Inventorier les noms historiques](spec.md#us67)

Ajouter une occurrence témoin dans un libellé visible et vérifier l’échec du contrôle. La retirer et vérifier le vert. Relire Réglages › Développement dans les deux langues.

[AC-67.1 à .3 et SC-067](spec.md#us67) · [T321 à T323](tasks.md#us67)

<a id="us68"></a>

### [US68 · Voir une publication réelle et un canal réellement vide](spec.md#us68)

Sur un inser publié lancé avec `INSER_DATA_DIR` jetable, choisir le canal vide réel et capturer la ligne d’état et la recherche manuelle en FR et EN. Lancer `bun scripts-release.ts publish` (ou `promote`), noter l’heure de fin, puis rechercher toutes les 5 s jusqu’à la proposition. Épuiser les 60 requêtes de l’API depuis le poste et relancer la recherche.

[AC-68.1 à .3 et SC-068](spec.md#us68) · [T326 à T329](tasks.md#us68)

<a id="us69"></a>

### [US69 · Refus de profil sur vrai daemon](spec.md#us69)

Préparer des racines jetables avec `prepare`. Pour chaque cas, lancer un vrai daemon dans le mauvais profil ou le suspendre, puis lancer le scénario et relever le rapport, le nombre de `run_flow` et les empreintes des témoins. Finir par une bascule Kernel vers Bash avec relance et un tour réussi.

[AC-69.1 à .3 et SC-069](spec.md#us69) · [T330 à T333](tasks.md#us69)

<a id="us70"></a>

### [US70 · Compatibilité historique RPC 2 prouvée ou retirée](spec.md#us70)

Compiler un termorcharness 0.2.23 depuis son tag, le poser comme paquet installé dans un profil jetable, installer un paquet tiers orcharness puis le retirer. Démarrer inser en ligne puis réseau coupé et relever le paquet actif et le repli. Ouvrir le même profil avec l’inser précédent puis `main` et comparer les captures.

[AC-70.1 à .3 et SC-070](spec.md#us70) · [T334 à T337](tasks.md#us70)

<a id="us71"></a>

### [US71 · Passer réellement à une deuxième épingle du Kernel](spec.md#us71)

Créer un profil jetable avec la build d’inser épinglée sur 0.6.1, ouvrir des sessions Kernel et Bash avec un tour chacune. Ouvrir sur le même profil la build épinglée sur la release suivante, relancer, relire et reprendre chaque session. Rendre le Kernel posé non exécutable, relancer et vérifier le retour arrière, puis rejouer un profil vierge réseau coupé.

[AC-71.1 à .3 et SC-071](spec.md#us71) · [T338 à T341](tasks.md#us71)

<a id="us72"></a>

### [US72 · Guider, décider le plan et réduire sur le vrai Kernel en cas d’échec](spec.md#us72)

Profil jetable sur Kernel 0.6.1 puis 0.6.8. Guider un tour remplacé, puis guider, geler le harness, dégeler et cliquer deux fois. Remplacer un plan depuis une seconde fenêtre, relancer l’app et relire la note, puis réduire un fil au repos avec le moteur qui mesure.

[AC-72.1 à .3 et SC-072](spec.md#us72) · [T342 à T345](tasks.md#us72)

<a id="us73"></a>

### [US73 · Variante depuis un message sur un hôte qualifié](spec.md#us73)

Kernel candidat choisi par `INSER_HARNESS_PACKAGE`, session de quatre messages et deux états de `src/filtre.rs` comme dans [docs/variante-fil.md](../../../../docs/variante-fil.md). Jouer les deux choix depuis le deuxième message et comparer les empreintes au reçu, puis geler le harness après la création et rouvrir. Rejouer sur 0.6.1 et 0.6.8 pour vérifier le repli.

[AC-73.1 à .3 et SC-073](spec.md#us73) · [T346 à T349](tasks.md#us73)

<a id="us74"></a>

### [US74 · Citations exactes sur le vrai Kernel et une forge d’essai](spec.md#us74)

Kernel réel, deux projets avec un fil au même titre, dépôt GitHub d’essai connecté par `gh`. Citer trois mots du second fil et une PR, faire avancer sa tête, supprimer la session citée, puis rouvrir le brouillon et envoyer. Passer le dépôt en privé et recommencer la citation.

[AC-74.1 à .3 et SC-074](spec.md#us74) · [T350 à T353](tasks.md#us74)

<a id="us75"></a>

### [US75 · Lier, suivre et lire une PR sur un vrai dépôt](spec.md#us75)

Sur un profil jetable lié au compte d’essai, ouvrir deux worktrees du dépôt d’essai et vérifier la suggestion. Pousser une tête B pendant le workflow de A, puis arrêter le suivi et compter les lectures du relais. Résoudre un fil sur github.com pendant une lecture dont la seconde page est coupée, puis rafraîchir.

[AC-75.1 à .3 et SC-075](spec.md#us75) · [T354 à T357](tasks.md#us75)

<a id="us76"></a>

### [US76 · Trois verdicts de revue avec un second compte](spec.md#us76)

Le premier compte crée la PR d’essai par `gh`. Le second, dans un profil inser jetable, publie les deux verdicts, tente une note sur une ligne rendue obsolète et une résolution sans droit. Couper l’accusé par le relais, puis faire résoudre un fil par le premier compte entre l’affichage et le clic.

[AC-76.1 à .3 et SC-076](spec.md#us76) · [T358 à T361](tasks.md#us76)

<a id="us77"></a>

### [US77 · Lire une pile de trois PR sur GitHub](spec.md#us77)

Créer trois PR empilées sur le dépôt d’essai, A en échec, et ouvrir la pile depuis C. Fusionner A sur github.com, préparer puis confirmer la mise à jour de base de B dans inser, constater le refus, recibler B sur github.com et relire. Modifier une base inser fermé et rouvrir.

[AC-77.1 à .3 et SC-077](spec.md#us77) · [T362 à T365](tasks.md#us77)

<a id="us78"></a>

### [US78 · Ports de deux worktrees joués dans l’app](spec.md#us78)

Créer deux worktrees du projet témoin, lancer un serveur dans le terminal de chacun et ouvrir les deux fiches. Cliquer chaque lien, arrêter A, relancer un processus tiers sur son port, puis fermer le terminal de A et revenir sur la fiche.

[AC-78.1 à .3 et SC-078](spec.md#us78) · [T366 à T368](tasks.md#us78)

<a id="us79"></a>

### [US79 · Moteur d’aperçu fourni et preuve web rejouée](spec.md#us79)

Lancer l’app sans moteur, ouvrir un aperçu et choisir l’ouverture externe. Avec le moteur retenu, arrêter puis relancer le serveur témoin pendant l’aperçu. Enregistrer une prise jusqu’à sa limite sur une page avec un champ rempli, relire puis joindre et retirer chaque pièce.

[AC-79.1 à .3 et SC-079](spec.md#us79) · [T369 à T372](tasks.md#us79)

<a id="us80"></a>

### [US80 · Sélecteur de fenêtres macOS et permission réels](spec.md#us80)

Ouvrir deux fenêtres témoins de même titre sur deux écrans, lancer inser sans `INSER_HARNESS=mock` ni pont mcp-app-desktop, choisir la seconde dans le sélecteur de macOS et masquer une zone. Retirer la permission, fermer une fenêtre entre sélection et capture, puis annuler le sélecteur.

[AC-80.1 à .3 et SC-080](spec.md#us80) · [T373 à T375](tasks.md#us80)

<a id="us81"></a>

### [US81 · Arrêt ciblé et départs du plan sûrs en cas d’échec réel](spec.md#us81)

Profil jetable sur Kernel réel avec moteur simulé, un tour à deux enfants et un travailleur, puis un plan de trois étapes. Arrêter A depuis une vue ancienne, geler et tuer le harness pendant un arrêt, relancer. Mettre le plan en pause dans deux fenêtres, confirmer l’arrêt global, couper et se reconnecter sur le profil sans commande de plan.

[AC-81.1 à .3 et SC-081](spec.md#us81) · [T376 à T379](tasks.md#us81)

<a id="us82"></a>

### [US82 · Objectif et preuves d’essai liés à une révision réelle](spec.md#us82)

Sur un profil jetable, avec un Kernel candidat et un compte moteur d’essai, définir un objectif à deux continuations contrôlé par un test, le casser puis le réparer. Lancer trois essais comparés, en faire échouer un, ouvrir les preuves, faire avancer une copie et relire, en FR puis en EN. Vérifier enfin sur 0.6.8 que l’objectif reste « À vérifier ».

[AC-82.1 à .3 et SC-082](spec.md#us82) · [T380 à T383](tasks.md#us82)

<a id="us83"></a>

### [US83 · Comparer trois moteurs et reprendre un essai sur le vrai Kernel](spec.md#us83)

Dépôt jetable propre, Kernel réel choisi par `INSER_HARNESS_PACKAGE`. Préparer trois couples, provoquer l’échec d’un départ en double-cliquant, rouvrir le groupe et relancer cet essai. Comparer les SHA de base des quatre copies et compter les départs dans le journal du daemon.

[AC-83.1 à .3 et SC-083](spec.md#us83) · [T384 à T387](tasks.md#us83)

<a id="us84"></a>

### [US84 · Appliquer un essai retenu sur le vrai Kernel](spec.md#us84)

Profil jetable, Kernel candidat, trois essais comparés sur un dépôt d’essai. Retenir B, relire, appliquer et comparer `git diff` au diff de B. Recommencer avec une modification du projet depuis une seconde fenêtre, puis avec la réponse coupée après l’effet, et relire le reçu à la réouverture, en FR puis en EN.

[AC-84.1 à .3 et SC-084](spec.md#us84) · [T388 à T391](tasks.md#us84)

<a id="us85"></a>

### [US85 · Assembler des contributions sur un hôte réel](spec.md#us85)

Profil jetable, option `missions` activée, Kernel candidat. Lancer une mission à deux producteurs et un dépendant, valider la proposition, assembler, contrôler et démarrer C. Rejouer en coupant la connexion après la création de la copie, puis avec une borne atteinte par B, en FR puis en EN.

[AC-85.1 à .3 et SC-085](spec.md#us85) · [T392 à T395](tasks.md#us85)

<a id="us86"></a>

### [US86 · Outils MCP réellement disponibles dans une session](spec.md#us86)

Kernel 0.6.8, deux projets et un serveur stdio local à trois outils. Modifier sa définition dans `mcp.json` puis tenter l’activation ; arrêter le serveur, déconnecter et rouvrir le fil. Sur Kernel candidat, connecter le serveur dans A et comparer A et B, en FR puis en EN.

[AC-86.1 à .3 et SC-086](spec.md#us86) · [T396 à T399](tasks.md#us86)

<a id="us87"></a>

### [US87 · Autoriser un vrai connecteur et insérer son prompt](spec.md#us87)

Kernel 0.6.8 sur un profil jetable, serveur de recette déclaré pour une session. Autoriser dans le navigateur, remplir le seul argument obligatoire, prévisualiser et insérer, puis rejouer avec une annulation et avec une révocation pendant le formulaire. Relire les journaux d’inser et du Kernel, en FR puis en EN.

[AC-87.1 à .3 et SC-087](spec.md#us87) · [T400 à T403](tasks.md#us87)

<a id="us88"></a>

### [US88 · Déclencher un travail depuis un vrai événement](spec.md#us88)

Relier le dépôt d’essai par le connecteur retenu, créer une règle sur l’échec de CI en mode brouillon et faire échouer un workflow. Relivrer trois fois la même livraison depuis GitHub, envoyer une livraison mal signée et une ancienne, tuer le service pendant l’examen puis révoquer la source. Vérifier un seul brouillon, les motifs et l’absence de session.

[AC-88.1 à .3 et SC-088](spec.md#us88) · [T404 à T407](tasks.md#us88)

<a id="us89"></a>

### [US89 · Serveur MCP lu par un vrai assistant sur un vrai Kernel](spec.md#us89)

Sur un profil jetable servi par le Kernel réel, lancer un tour long, autoriser l’assistant tiers sur un projet et un second client sur un autre. Faire lister et lire, tenter un projet exclu et une mutation, puis retirer le premier client pendant une pagination. Vérifier le journal des refus et que le tour réel se termine.

[AC-89.1 à .3 et SC-089](spec.md#us89) · [T408 à T411](tasks.md#us89)

<a id="us90"></a>

### [US90 · Actions MCP sur le vrai Kernel, arrêt ciblé et provenance](spec.md#us90)

Sur un profil jetable, faire créer une session par un vrai client MCP, approuver, guider le tour puis demander son arrêt et lancer un nouveau tour avant l’accord. Redémarrer inser pendant une demande approuvée et renvoyer la même clé. Vérifier le fil, les reçus et l’absence de second effet.

[AC-90.1 à .3 et SC-090](spec.md#us90) · [T412 à T415](tasks.md#us90)

<a id="us91"></a>

### [US91 · Bibliothèque : conflit, source manquante et retrait d’accès à l’écran](spec.md#us91)

Avec deux identités sur la même bibliothèque, enregistrer une v1, supprimer une de ses pièces sur disque et repartir d’elle. Ouvrir la même base chez les deux auteurs et valider l’un après l’autre. Retirer le second, le faire chercher un titre privé et vérifier les empreintes sur disque.

[AC-91.1 à .3 et SC-091](spec.md#us91) · [T416 à T419](tasks.md#us91)

<a id="us92"></a>

### [US92 · Document interactif produit par un vrai tour](spec.md#us92)

Sur un profil jetable servi par le Kernel réel, demander un rapport au format retenu, enregistrer la réponse et l’ouvrir dans le fil. Filtrer, exporter, passer en vue statique, refuser une demande et annoter un bloc, en français puis en anglais. Comparer l’empreinte de la bibliothèque avant et après.

[AC-92.1 à .3 et SC-092](spec.md#us92) · [T420 à T423](tasks.md#us92)

<a id="us93"></a>

### [US93 · Partager une version avec un invité réel](spec.md#us93)

Partager la v2 en commentaire, créer la v3, puis ouvrir le lien depuis un navigateur sur un autre poste et commenter. Tenter une autre version avec un lien en lecture seule. Révoquer pendant une saisie, valider puis recharger, et vérifier les retours côté propriétaire.

[AC-93.1 à .3 et SC-093](spec.md#us93) · [T424 à T427](tasks.md#us93)
