# Continuer ailleurs et partager un résultat

Lot 08 · Spécification proposée le 15 décembre 2026 · [Périmètre et priorités](../spec.md)

Retrouver la même session sur un autre appareil et partager une version choisie sans donner accès à son projet.

[Étude](research.md) · [Plan](plan.md) · [Données](data-model.md) · [Contrats](contracts/partage.md) · [Tâches](tasks.md) · [Recette](quickstart.md)

## Parcours et dépendances

| Histoire | Priorité | Prérequis fonctionnels |
|---|---|---|
| [US44 · Rattacher un hôte Agents distant](spec.md#us44) | P2 | [US39](../007-services/spec.md#us39) |
| [US45 · Suivre et décider depuis une application mobile](spec.md#us45) | P2 | [US44](spec.md#us44), [US36](../006-activite/spec.md#us36) |
| [US46 · Conserver une bibliothèque de résultats versionnés](spec.md#us46) | P2 | Aucun autre récit |
| [US47 · Consulter un document interactif produit par le fil](spec.md#us47) | P2 | [US46](spec.md#us46) |
| [US48 · Partager une version et recueillir des retours](spec.md#us48) | P2 | [US46](spec.md#us46), [US44](spec.md#us44) |

Les dépendances concernent la livraison. Chaque scénario peut être testé isolément avec les données de la [recette](quickstart.md). Les limites et choix proposés sont précisés dans l’[étude](research.md).

<a id="us44"></a>

## US44 · Rattacher un hôte Agents distant · P2

En tant que développeuse avec plusieurs machines, je veux retrouver les sessions d’un hôte choisi depuis un autre poste ou le Web afin de poursuivre le même travail à distance.

**Pourquoi maintenant** — Un dossier SSH dans Editor ne fournit pas la continuité d’une session Agents, ses autorisations ni son journal.

**FR-044** — Le propriétaire doit pouvoir associer un appareil, limiter ses projets et commandes, distinguer la machine en permanence et révoquer l’accès. Le client distant doit relire, créer ou reprendre un fil selon les droits accordés.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-44.1 | deux hôtes possèdent un projet et un fil de même nom | je sélectionne l’hôte B puis poursuis son fil depuis un autre poste | le journal et les réponses viennent de B uniquement, le dossier et les processus restent sur B |
| AC-44.2 | l’hôte est hors ligne, sa version est incompatible ou l’appareil n’a qu’un droit de lecture | je tente d’envoyer | le statut et la dernière synchronisation sont visibles, le texte reste local et aucun travail ne part sur une autre machine |
| AC-44.3 | une décision a été traitée sur le poste principal ou l’appareil est révoqué | le client se reconnecte | la décision disparaît ou le rattachement est refusé, aucun ancien ordre n’est rejoué et le travail de l’hôte continue |

**SC-044 · Test indépendant** — Depuis deux clients et deux hôtes homonymes, chaque message atteint seulement la session choisie. Une reconnexion n’ajoute aucun tour et un appareil révoqué ne reçoit plus de données.

**Repères** — [T3 Code · Accès web, SSH et appareils associés](https://t3.codes/docs/remote-access) · [Synara · Alto et hôtes distants](https://www.trysynara.com/docs/features/remote-connections) · [Paradev · Accès distant et révocation](https://docs.paradev.com/remote-access).

[Découpage](tasks.md#us44) · [Contrat](contracts/partage.md#us44) · [Recette](quickstart.md#us44)

<a id="us45"></a>

## US45 · Suivre et décider depuis une application mobile · P2

En tant que responsable en déplacement, je veux ouvrir une alerte sur téléphone ou tablette, revoir la demande et répondre afin de débloquer le bon agent sans revenir à mon bureau.

**Pourquoi maintenant** — Le téléphone doit offrir une décision contextualisée tout en protégeant les données visibles depuis l’écran verrouillé.

**FR-045** — Un client installable iOS et Android, adapté aussi à la tablette, doit proposer association, liste, fil, diff, saisie, décision et révocation. L’alerte par défaut ne contient aucun extrait du projet.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-45.1 | une permission ciblée attend sur B | j’ouvre l’alerte, relis le diff et confirme une réponse ponctuelle | le client montre hôte, projet, effet et tour avant validation, la réponse unique est visible sur le poste et le mobile |
| AC-45.2 | le téléphone est hors connexion ou la demande a déjà été traitée | je prépare une réponse puis reviens en ligne | le texte reste en brouillon, une décision périmée ne part pas et la dernière décision est relue |
| AC-45.3 | l’appareil est perdu ou les notifications sont refusées | je révoque l’appareil depuis l’hôte ou consulte le compte encore autorisé | l’accès révoqué cesse, les notifications sont invalidées et la liste reste utilisable sans permission de notification |

**SC-045 · Test indépendant** — La même recette sur iPhone, tablette et Android produit une seule décision par demande, zéro extrait sur écran verrouillé et zéro validation hors ligne rejouée.

**Repères** — [T3 Code · Notifications mobiles](https://t3.codes/docs/mobile-notifications) · [Synara · Clients iPhone et iPad en bêta](https://www.trysynara.com/docs/features/remote-connections) · [Paradev · Applications iOS, iPadOS et Android](https://docs.paradev.com/mobile).

[Découpage](tasks.md#us45) · [Contrat](contracts/partage.md#us45) · [Recette](quickstart.md#us45)

<a id="us46"></a>

## US46 · Conserver une bibliothèque de résultats versionnés · P2

En tant que responsable d’équipe, je veux enregistrer une réponse, une preuve ou un document dans une bibliothèque de projet afin de retrouver la version validée indépendamment du fil.

**Pourquoi maintenant** — Une image ou une réponse consultable dans la fiche d’une session n’offre pas d’historique à l’échelle du projet.

**FR-046** — La bibliothèque doit permettre de choisir les contenus, nommer, classer, rechercher, comparer, exporter et restaurer sous une nouvelle version. Chaque version indique auteur, provenance, accès et date.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-46.1 | j’enregistre deux versions d’un rapport puis archive la session | je recherche la première et la restaure | les deux originales restent lisibles et la restauration crée une troisième version avec sa provenance |
| AC-46.2 | un fichier source manque ou deux auteurs publient sur la même base | je valide la seconde modification | les éléments manquants sont signalés et le conflit propose une comparaison ou une variante sans écrasement |
| AC-46.3 | l’enregistrement est interrompu ou un collègue n’a plus accès au projet | je rouvre la bibliothèque | la dernière version complète reste lisible pour les lecteurs autorisés et un résultat privé ne fuite pas dans la recherche |

**SC-046 · Test indépendant** — Deux versions suivies d’une restauration donnent trois versions retrouvables. L’export de la première garde le même contenu après archivage du fil et après un enregistrement interrompu.

**Repères** — [Synara · Bibliothèque versionnée dans les Hubs](https://www.trysynara.com/docs/features/hubs) · [Paradev · Pages et versions](https://docs.paradev.com/pages) · [T3 Code · Contenus rendus dans le fil](https://t3.codes/docs/html-renders).

[Découpage](tasks.md#us46) · [Contrat](contracts/partage.md#us46) · [Recette](quickstart.md#us46)

<a id="us47"></a>

## US47 · Consulter un document interactif produit par le fil · P2

En tant que relectrice, je veux explorer un rapport avec filtres et annotations à côté du fil afin de vérifier les résultats sans installer ni exécuter le contenu reçu.

**Pourquoi maintenant** — Le partage nécessite une représentation inspectable et un repli statique utilisable lorsque le rendu interactif n’est pas admis.

**FR-047** — Un document versionné doit pouvoir combiner texte, images, tableaux filtrables, graphiques et formulaire borné. Les formats non admis offrent une représentation statique. Tout effet externe passe par une décision distincte.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-47.1 | un rapport propose un tableau et une série de mesures | je filtre les lignes puis exporte la vue | les données d’origine sont inchangées et l’export indique la version et les filtres choisis |
| AC-47.2 | un document demande un outil, un accès fichier ou une publication | je refuse l’action | le contenu consultable reste disponible, le refus n’écrit rien et l’auteur du document ne peut pas augmenter ses droits |
| AC-47.3 | la version devient incompatible ou le rendu échoue | je reviens au fil | un aperçu statique relisible ou un diagnostic est proposé, les notes et les versions précédentes restent intactes |

**SC-047 · Test indépendant** — Deux lecteurs appliquent des filtres différents sans modifier les données source. Une action refusée produit zéro effet et la même version reste lisible en mode statique.

**Repères** — [T3 Code · Visuels et MCP Apps](https://t3.codes/docs/html-renders) · [Synara · Visuels intégrés](https://www.trysynara.com/docs/features/inline-visuals) · [Paradev · Pages interactives et versions](https://docs.paradev.com/pages).

[Découpage](tasks.md#us47) · [Contrat](contracts/partage.md#us47) · [Recette](quickstart.md#us47)

<a id="us48"></a>

## US48 · Partager une version et recueillir des retours · P2

En tant que responsable de livraison, je veux donner à un invité un accès limité à un résultat précis afin de recueillir ses retours sans ouvrir mon espace de travail.

**Pourquoi maintenant** — Un lien vers une session complète exposerait davantage d’informations que la preuve sélectionnée.

**FR-048** — Le propriétaire doit prévisualiser le contenu invité, choisir une version figée, un droit lecture ou commentaire et une expiration, puis suivre ou révoquer le partage. Les commentaires se rattachent à cette version.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-48.1 | je partage la version 2 avec droit de commentaire puis crée la version 3 | l’invité ouvre le lien et commente une zone | il voit seulement la version 2 et les annotations autorisées, son retour apparaît sur cette version sans accès au fil ni aux outils |
| AC-48.2 | l’invité est en lecture seule ou demande une autre version | il tente de commenter ou de naviguer vers le projet | l’action est refusée, aucun contenu hors partage, chemin privé ou identifiant de session n’est révélé |
| AC-48.3 | je révoque le lien ou il expire pendant la saisie | l’invité valide puis recharge | aucun nouveau commentaire n’est accepté, le brouillon peut être copié localement et les retours déjà enregistrés restent visibles au propriétaire |

**SC-048 · Test indépendant** — Un lien version 2 ne donne accès ni à la version 3 ni au fil. Après expiration ou révocation, la lecture suivante et l’ajout de commentaire sont refusés.

**Repères** — [T3 Code · Liens invités en Labs](https://t3.codes/docs/guest-links) · [Synara · Bibliothèque de projet](https://www.trysynara.com/docs/features/hubs) · [Paradev · Partage, commentaires et versions](https://docs.paradev.com/pages).

[Découpage](tasks.md#us48) · [Contrat](contracts/partage.md#us48) · [Recette](quickstart.md#us48)
