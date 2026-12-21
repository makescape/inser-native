# Préparer et vérifier les environnements

Lot 04 · Spécification proposée le 15 décembre 2026 · [Périmètre et priorités](../spec.md)

Choisir les dépôts, démarrer deux variantes sans collision et joindre une preuve web ou native à la bonne session.

[Étude](research.md) · [Plan](plan.md) · [Données](data-model.md) · [Contrats](contracts/environnements.md) · [Tâches](tasks.md) · [Recette](quickstart.md)

## Parcours et dépendances

| Histoire | Priorité | Prérequis fonctionnels |
|---|---|---|
| [US19 · Travailler sur plusieurs dépôts dans un seul fil](spec.md#us19) | P1 | Aucun autre récit |
| [US20 · Automatiser les actions d’un projet](spec.md#us20) | P1 | Aucun autre récit |
| [US21 · Libérer un worktree sans perdre son résultat](spec.md#us21) | P1 | Aucun autre récit |
| [US22 · Retrouver les ports du bon worktree sur Mac](spec.md#us22) | P1 | Aucun autre récit |
| [US23 · Naviguer dans un aperçu de session](spec.md#us23) | P1 | [US22](spec.md#us22) |
| [US24 · Joindre un élément web et son diagnostic](spec.md#us24) | P1 | [US23](spec.md#us23), [US07](../002-contexte-revue/spec.md#us07) |
| [US25 · Capturer une fenêtre d’application native](spec.md#us25) | P1 | Aucun autre récit |
| [US26 · Vérifier sur simulateur iOS ou émulateur Android](spec.md#us26) | P2 | [US25](spec.md#us25) |

Les dépendances concernent la livraison. Chaque scénario peut être testé isolément avec les données de la [recette](quickstart.md). Les limites et choix proposés sont précisés dans l’[étude](research.md).

<a id="us19"></a>

## US19 · Travailler sur plusieurs dépôts dans un seul fil · P1

En tant que développeuse qui modifie une API et son client, je veux regrouper les dépôts dans un fil afin de contrôler séparément leurs changements.

**Pourquoi maintenant** — Editor accepte plusieurs racines. Leur ajout dans Agents doit rendre explicite l’isolation réelle de chacune.

**FR-019** — Le démarrage doit désigner une racine principale et des dossiers supplémentaires sur le même hôte. Pour chaque racine, montrer l’accès effectif, l’isolation, le diff, les approbations et la destination Git.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-19.1 | deux dépôts contiennent chacun un fichier src/index.rs | je les sélectionne et approuve seulement le premier changement | chaque effet est qualifié par dépôt et seule la racine autorisée est modifiée |
| AC-19.2 | le second dossier reste en accès direct, est un alias ou n’est pas pris en charge | je prépare une session isolée | le mode réel est affiché avant départ, le doublon est éliminé et je peux retirer le dossier ou préparer une autre session |
| AC-19.3 | le second dépôt disparaît en cours de revue | je publie les changements du premier après confirmation | aucune écriture ne vise l’autre dépôt, le résultat de chaque racine se lit séparément et la reconnexion requiert sa réidentification |

**SC-019 · Test indépendant** — Deux dépôts avec le même chemin relatif produisent deux diffs distincts, deux décisions indépendantes et aucune écriture croisée. Un seul dépôt conserve son comportement actuel.

**Repères** — [T3 Code · Worktrees et PR par dépôt](https://t3.codes/docs/multi-repo-projects) · [Synara · Portée des dossiers supplémentaires](https://www.trysynara.com/docs/features/multiple-folders) · [Paradev · Multi-dépôts dans les espaces cloud](https://docs.paradev.com/workspaces).

[Découpage](tasks.md#us19) · [Contrat](contracts/environnements.md#us19) · [Recette](quickstart.md#us19)

<a id="us20"></a>

## US20 · Automatiser les actions d’un projet · P1

En tant que développeur, je veux définir une fois la préparation, le lancement, les tests et le nettoyage du projet afin de retrouver le même environnement dans chaque worktree.

**Pourquoi maintenant** — Deux essais comparables exigent les mêmes commandes avec un dossier et des processus séparés.

**FR-020** — Les actions de projet doivent avoir une définition versionnée lisible et un déclenchement manuel. Les étapes automatiques à la création ou à la fermeture demandent un accord limité au projet, à l’action et à la version relue.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-20.1 | une préparation approuvée crée deux worktrees distincts | je démarre chacun et lance les tests | chaque étape tourne dans sa racine, une fois par déclenchement, avec état, sortie limitée, durée, code de fin et arrêt ciblé |
| AC-20.2 | la définition change ou la préparation échoue | une étape dépendante devrait partir | aucune commande modifiée ne s’exécute sans relecture, les étapes dépendantes restent bloquées et je peux reprendre l’étape en échec |
| AC-20.3 | je ferme pendant un lancement ou annule un nettoyage | je rouvre le projet | le processus connu est retrouvé ou marqué à vérifier, un nettoyage interrompu garde le dossier et aucune exécution inconnue n’est redoublée |

**SC-020 · Test indépendant** — Deux créations simultanées et un événement répété donnent exactement deux préparations. Un échec sur A laisse B utilisable et une nouvelle définition demande un nouvel accord.

**Repères** — [T3 Code · Actions du dépôt](https://t3.codes/docs/t3-json) · [Synara · Préparation du worktree](https://www.trysynara.com/docs/workflows/worktrees) · [Paradev · Scripts de création, exécution et fermeture](https://docs.paradev.com/setup-teardown-scripts).

[Découpage](tasks.md#us20) · [Contrat](contracts/environnements.md#us20) · [Recette](quickstart.md#us20)

<a id="us21"></a>

## US21 · Libérer un worktree sans perdre son résultat · P1

En tant que responsable de plusieurs essais, je veux connaître les conséquences d’un nettoyage afin de libérer l’espace sans supprimer un résultat utile.

**Pourquoi maintenant** — L’archivage du fil, la fermeture du terminal et la suppression du dossier sont des décisions différentes.

**FR-021** — L’aperçu doit montrer chemin, état Git, fichiers non suivis, points récupérables, activités et éléments conservés. Une libération ne vise qu’une copie gérée et exige une confirmation fraîche.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-21.1 | j’archive un essai terminé puis demande à libérer sa copie propre | je confirme après l’aperçu et l’arrêt de ses processus | le dossier prévu disparaît, le fil et ses reçus restent disponibles et les autres copies restent actives |
| AC-21.2 | un fichier apparaît après l’aperçu, une fenêtre utilise la copie ou le dossier est partagé | je confirme l’ancien écran | la suppression est refusée et je peux préserver le travail puis demander un nouvel aperçu |
| AC-21.3 | le nettoyage préparatoire échoue ou la réponse de libération est perdue | je reviens sur la session | l’état du dossier et le reçu sont relus avant tout nouvel essai, sans effacer le fil ou un autre dossier |

**SC-021 · Test indépendant** — Pour une copie propre, une copie modifiée et un dossier direct, seule la première est libérée après confirmation. L’archivage seul supprime zéro copie.

**Repères** — [T3 Code · Cycle de vie des fils](https://t3.codes/docs/thread-sidebar) · [Synara · Vérifications avant nettoyage](https://www.trysynara.com/docs/workflows/worktrees) · [Paradev · Étape de fermeture](https://docs.paradev.com/setup-teardown-scripts).

[Découpage](tasks.md#us21) · [Contrat](contracts/environnements.md#us21) · [Recette](quickstart.md#us21)

<a id="us22"></a>

## US22 · Retrouver les ports du bon worktree sur Mac · P1

En tant que développeuse qui lance deux versions du même projet, je veux ouvrir le serveur de chaque session afin de tester la bonne version.

**Pourquoi maintenant** — La détection actuelle sur Windows ne couvre pas le Mac et un numéro de port seul n’identifie pas la bonne session.

**FR-022** — La fiche doit suivre les serveurs locaux attribuables à la session, montrer leur adresse, leur processus et leur provenance, et accepter une URL locale manuelle clairement distinguée.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-22.1 | A et B exécutent deux serveurs sur des ports différents | j’ouvre chaque fiche puis arrête A | chaque lien ouvre le bon serveur, celui de A disparaît et B reste joignable |
| AC-22.2 | deux processus ont un parent commun ou un port est réutilisé | l’association est ambiguë | aucun serveur n’est attribué par défaut, je peux vérifier une adresse manuelle et aucun processus tiers ne peut être arrêté |
| AC-22.3 | la lecture système est refusée ou un serveur change de port | je reviens sur la fiche | le dernier relevé est daté et invalidé, l’actualisation ou la saisie manuelle reste disponible sans présenter un port fermé comme actif |

**SC-022 · Test indépendant** — Deux worktrees actifs puis une réutilisation de port ne produisent aucune ouverture croisée. Un serveur tiers hors de ces dossiers n’est jamais arrêté.

**Repères** — [T3 Code · Aperçu d’un serveur](https://t3.codes/docs/browser) · [Synara · Suivi des serveurs](https://www.trysynara.com/docs/features/organize) · [Paradev · Attribution et ouverture des ports](https://docs.paradev.com/ports).

[Découpage](tasks.md#us22) · [Contrat](contracts/environnements.md#us22) · [Recette](quickstart.md#us22)

<a id="us23"></a>

## US23 · Naviguer dans un aperçu de session · P1

En tant que développeuse web, je veux vérifier ma page dans un onglet à côté du fil afin d’itérer sans perdre le contexte de la session.

**Pourquoi maintenant** — Un simple lien externe dépanne mais ne permet pas de garder une navigation et des preuves attachées au fil.

**FR-023** — Un onglet intégré doit rendre la page du serveur choisi, permettre navigation, retour, actualisation, saisie et redimensionnement avec un état séparé par session. L’ouverture externe reste disponible et identifiée.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-23.1 | deux sessions affichent la même application avec des données différentes | je navigue dans A, redimensionne et passe à B | la page reste interactive dans le panneau, l’URL, l’historique et les données de navigation sont propres à chaque session |
| AC-23.2 | le moteur d’aperçu manque ou une navigation quitte l’origine autorisée | j’ouvre la page | le panneau demande une décision et propose l’ouverture externe, sans importer mes données de navigation personnelles |
| AC-23.3 | le serveur ou le rendu s’arrête pendant la consultation | je relance le rendu puis reconnecte le serveur | le fil et le terminal restent utilisables, l’ancienne image est signalée comme figée et le bon onglet reprend |

**SC-023 · Test indépendant** — Deux onglets reproduisent une navigation et une saisie indépendantes. La fermeture de A ne coupe ni B ni son serveur. Un lien externe seul échoue à cette recette.

**Repères** — [T3 Code · Onglet navigateur](https://t3.codes/docs/browser) · [Synara · Vérification à plusieurs tailles](https://www.trysynara.com/docs/workflows/browser-verification) · [Paradev · Navigation et outils intégrés](https://docs.paradev.com/browser).

[Découpage](tasks.md#us23) · [Contrat](contracts/environnements.md#us23) · [Recette](quickstart.md#us23)

<a id="us24"></a>

## US24 · Joindre un élément web et son diagnostic · P1

En tant que relecteur d’interface, je veux montrer un élément précis avec une capture et les erreurs associées afin de rendre une régression reproductible.

**Pourquoi maintenant** — La description seule ne contient ni la taille d’affichage, ni l’état de la page, ni l’erreur observée.

**FR-024** — Je dois pouvoir choisir un élément, annoter une capture ou un court enregistrement, inspecter les erreurs console et réseau et sélectionner les seules données jointes au brouillon.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-24.1 | une page affiche un bouton décalé et une requête en erreur | je pointe le bouton, annote sa zone et ajoute l’erreur | la fiche contient origine, dimensions, élément, instant et extrait relu, sans en-tête privé ni corps de requête par défaut |
| AC-24.2 | la page change pendant la sélection ou un élément est inaccessible | je valide l’annotation | le décalage est indiqué, je peux refaire la sélection ou garder uniquement la capture sans inventer de cible |
| AC-24.3 | un enregistrement atteint sa limite ou le rendu tombe | je reviens au brouillon | un clip finalisé est prévisualisable, une prise incomplète est signalée et je peux retirer chaque pièce avant tout transfert |

**SC-024 · Test indépendant** — Une faute visuelle et une erreur réseau sont reproduites à partir du brouillon. Une donnée marquée privée, une requête non choisie et un clip retiré n’apparaissent jamais dans l’envoi.

**Repères** — [T3 Code · Sélection, annotation et enregistrement](https://t3.codes/docs/browser) · [Synara · Console, réseau et preuves](https://www.trysynara.com/docs/workflows/browser-verification) · [Paradev · Inspection de la page](https://docs.paradev.com/browser).

[Découpage](tasks.md#us24) · [Contrat](contracts/environnements.md#us24) · [Recette](quickstart.md#us24)

<a id="us25"></a>

## US25 · Capturer une fenêtre d’application native · P1

En tant que développeuse desktop, je veux joindre une fenêtre précise et annoter la zone concernée afin de documenter un défaut sans montrer mon bureau.

**Pourquoi maintenant** — L’ajout d’une image existe. La sélection contrôlée d’une fenêtre manque dans la tâche.

**FR-025** — Un sélecteur système doit identifier la fenêtre consentie, laisser recadrer, masquer et prévisualiser une image avant son ajout à un fil explicitement choisi.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-25.1 | deux fenêtres ont le même titre sur des écrans différents | je choisis la seconde et masque une zone | l’aperçu et le fichier final montrent uniquement cette fenêtre recadrée avec le masquage appliqué aux pixels |
| AC-25.2 | la permission est refusée ou la fenêtre disparaît entre sélection et capture | je confirme | aucun bureau ni autre fenêtre ne remplace la cible et l’ajout manuel d’image reste possible |
| AC-25.3 | je ferme l’aperçu sans joindre ou change de session | je reviens aux brouillons | aucune image abandonnée n’est envoyée, la destination doit être reconfirmée et le temporaire non référencé est nettoyé |

**SC-025 · Test indépendant** — Sur deux fenêtres homonymes, une seule image du bon contenu est attachée. Le refus et l’annulation produisent zéro pièce et zéro capture de secours.

**Repères** — [T3 Code · Capture d’une fenêtre](https://t3.codes/docs/snap-shot) · [Synara · AppSnap depuis le compositeur](https://www.trysynara.com/docs/features/composer) · [Paradev · Pilote natif distinct et permissions](https://docs.paradev.com/computer).

[Découpage](tasks.md#us25) · [Contrat](contracts/environnements.md#us25) · [Recette](quickstart.md#us25)

<a id="us26"></a>

## US26 · Vérifier sur simulateur iOS ou émulateur Android · P2

En tant que développeur mobile, je veux choisir un appareil virtuel et joindre le résultat de mon test afin de préciser la plateforme et l’état réellement vérifiés.

**Pourquoi maintenant** — Une simple capture de fenêtre n’indique pas quel environnement a produit le résultat.

**FR-026** — Le panneau doit lister les environnements éligibles, distinguer démarrage, réservation et libération, ouvrir l’app choisie après accord et associer capture, version et orientation à l’essai.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-26.1 | un simulateur iOS et un émulateur Android sont disponibles | je choisis une cible libre, ouvre l’application et capture l’écran | le brouillon identifie la plateforme, la version, l’app et l’orientation observées, avec possibilité de retirer l’image |
| AC-26.2 | les outils requis manquent ou une autre session utilise l’appareil | je demande le démarrage | le motif et les choix disponibles sont affichés, aucune installation, réinitialisation ou prise de contrôle implicite |
| AC-26.3 | la session perd la connexion pendant l’essai | je reviens puis libère la cible | la réservation est relue et la libération laisse l’appareil dans son état (modifié le 18 décembre, voir [US57](../009-suite-int68/spec.md#us57)) |

**SC-026 · Test indépendant** — Deux sessions concurrentes ne possèdent jamais simultanément la même cible exclusive. La preuve iOS et la preuve Android restent distinguables et le simulateur déjà lancé par l’utilisateur reste actif.

**Repères** — [T3 Code · Simulateurs et émulateurs](https://t3.codes/docs/devices) · [Synara · Cycle de vie du simulateur iOS](https://www.trysynara.com/docs/features/ios-simulator) · [Paradev · Outillage natif distinct](https://docs.paradev.com/computer).

[Découpage](tasks.md#us26) · [Contrat](contracts/environnements.md#us26) · [Recette](quickstart.md#us26)
