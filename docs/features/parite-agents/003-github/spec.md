# Terminer une revue GitHub

Lot 03 · Spécification proposée le 15 décembre 2026 · [Périmètre et priorités](../spec.md)

Partir du bon commit, traiter les échecs et les discussions, puis décider explicitement de ce qui sera publié ou fusionné.

[Étude](research.md) · [Plan](plan.md) · [Données](data-model.md) · [Contrats](contracts/github.md) · [Tâches](tasks.md) · [Recette](quickstart.md)

## Parcours et dépendances

| Histoire | Priorité | Prérequis fonctionnels |
|---|---|---|
| [US11 · Lier la bonne PR à la session](spec.md#us11) | P0 | Aucun autre récit |
| [US12 · Suivre la CI sur la révision courante](spec.md#us12) | P0 | [US11](spec.md#us11) |
| [US13 · Lire les discussions et les conflits](spec.md#us13) | P0 | [US11](spec.md#us11) |
| [US14 · Préparer et vérifier une correction depuis la PR](spec.md#us14) | P0 | [US12](spec.md#us12), [US13](spec.md#us13) |
| [US15 · Publier un brouillon et compléter la PR](spec.md#us15) | P1 | [US11](spec.md#us11) |
| [US16 · Publier une revue et traiter une discussion](spec.md#us16) | P1 | [US13](spec.md#us13) |
| [US17 · Fusionner en squash sur une tête vérifiée](spec.md#us17) | P1 | [US12](spec.md#us12), [US13](spec.md#us13) |
| [US18 · Gérer une pile de PR dépendantes](spec.md#us18) | P2 | [US15](spec.md#us15), [US17](spec.md#us17) |

Les dépendances concernent la livraison. Chaque scénario peut être testé isolément avec les données de la [recette](quickstart.md). Les limites et choix proposés sont précisés dans l’[étude](research.md).

<a id="us11"></a>

## US11 · Lier la bonne PR à la session · P0

En tant que développeuse avec plusieurs worktrees, je veux identifier la PR de cette session afin de relire la bonne branche même quand le dossier principal suit une autre branche.

**Pourquoi maintenant** — Aujourd’hui la fiche peut lire la PR du dossier principal. Une association erronée invalide toutes les décisions suivantes.

**FR-011** — La fiche doit proposer le lien publié par la session, permettre une liaison par URL ou numéro qualifié, montrer dépôt, source, cible et révision, puis délier sans modifier GitHub.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-11.1 | le dossier principal pointe sur la PR 4 et mon worktree a publié la 12 | j’ouvre la fiche du worktree | la PR 12 et sa révision sont identifiées, la 4 ne la remplace pas |
| AC-11.2 | deux forks possèdent une PR 12 ou la branche a plusieurs candidates | je saisis seulement 12 | Inser me fait choisir un dépôt et une source avant de retenir la liaison |
| AC-11.3 | la forge devient indisponible après la liaison | je relance Inser, rétablis la connexion puis délie | le dernier état est daté et non modifiable, la mise à jour reprend et le retrait local ne ferme aucune PR |

**SC-011 · Test indépendant** — Sur deux dépôts homonymes, un fork et deux branches locales, les quatre ouvertures retrouvent la PR attendue. Aucune écriture distante n’est émise.

**Repères** — [T3 Code · PR liées aux fils](https://t3.codes/docs/source-control) · [Synara · Liaison par URL ou numéro](https://www.trysynara.com/docs/workflows/pull-requests) · [Paradev · Espace associé à la PR](https://docs.paradev.com/pull-requests).

[Découpage](tasks.md#us11) · [Contrat](contracts/github.md#us11) · [Recette](quickstart.md#us11)

<a id="us12"></a>

## US12 · Suivre la CI sur la révision courante · P0

En tant que mainteneur, je veux savoir quels contrôles bloquent la PR afin de réagir au bon échec depuis mon fil.

**Pourquoi maintenant** — Une pastille verte attachée au commit précédent masque un échec en cours.

**FR-012** — Chaque contrôle doit afficher son nom, son statut, son caractère requis quand connu, l’essai, la révision évaluée et le lien du run. Le suivi doit pouvoir être activé et arrêté.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-12.1 | un test requis échoue et un contrôle facultatif réussit sur A | j’active le suivi puis ouvre l’échec | le test bloquant est isolé avec son lien et son extrait autorisé, une seule alerte est créée pour cette transition |
| AC-12.2 | B remplace A pendant le chargement des résultats | les résultats verts de A arrivent ensuite | ils restent dans l’historique de A, la CI de B est en attente ou inconnue et la fusion reste bloquée |
| AC-12.3 | le quota de lecture est atteint ou un journal n’est pas accessible | je consulte puis arrête le suivi | la date et le motif sont lisibles, un lien remplace l’extrait manquant et aucune nouvelle interrogation périodique ne part |

**SC-012 · Test indépendant** — Sur deux commits, deux tentatives et trois livraisons du même événement, zéro faux vert, une seule alerte pour l’échec répété et aucun suivi après arrêt.

**Repères** — [T3 Code · Surveillance et réveil du fil](https://t3.codes/docs/source-control) · [Synara · Contrôles et suivi des échecs](https://www.trysynara.com/docs/workflows/pull-requests) · [Paradev · Statut de la PR](https://docs.paradev.com/pull-requests).

[Découpage](tasks.md#us12) · [Contrat](contracts/github.md#us12) · [Recette](quickstart.md#us12)

<a id="us13"></a>

## US13 · Lire les discussions et les conflits · P0

En tant que responsable de PR, je veux filtrer les demandes ouvertes et localiser les conflits afin de savoir ce qui reste à corriger.

**Pourquoi maintenant** — Une demande résolue ou une ligne déplacée ne doit pas être présentée comme une instruction encore valide.

**FR-013** — La revue doit distinguer commentaires généraux, fils résolus, ouverts et obsolètes, verdicts et conflits de fusion. Un lien ouvre le bon côté du bon fichier si la version correspond.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-13.1 | la PR contient un fil résolu, un ouvert, un ancien et un commentaire général | je filtre les demandes actives | le fil ouvert reste prioritaire, le général est distinct et les autres restent consultables avec leur statut |
| AC-13.2 | un renommage rend la ligne introuvable ou la forge ignore encore la fusionnabilité | j’ouvre le détail | je vois l’ancien extrait et le lien GitHub ou l’état inconnu, sans saut vers une autre ligne |
| AC-13.3 | une autre personne résout le fil pendant ma lecture | je rafraîchis après un échec de pagination | le caractère incomplet disparaît seulement après lecture complète et la demande quitte la liste active sans effacer mon brouillon |

**SC-013 · Test indépendant** — Sur quatre types de retours et deux pages, le compteur actif correspond aux demandes ouvertes. Aucun lien n’ouvre une ligne d’une autre révision.

**Repères** — [T3 Code · Revue et commentaires liés](https://t3.codes/docs/source-control) · [Synara · Commentaires, conflits et contexte](https://www.trysynara.com/docs/workflows/pull-requests) · [Paradev · Discussions et changements de PR](https://docs.paradev.com/pull-requests).

[Découpage](tasks.md#us13) · [Contrat](contracts/github.md#us13) · [Recette](quickstart.md#us13)

<a id="us14"></a>

## US14 · Préparer et vérifier une correction depuis la PR · P0

En tant que développeuse d’astreinte, je veux réunir les échecs et remarques choisis dans le fil pertinent afin de vérifier le correctif sans reconstituer la revue à la main.

**Pourquoi maintenant** — C’est le parcours qui transforme les informations de la forge en travail vérifiable dans Inser.

**FR-014** — « Préparer une correction » doit produire un brouillon privé et modifiable avec les éléments choisis, la base et les liens. Je peux choisir le fil existant ou une nouvelle session isolée, relire le diff puis suivre le prochain contrôle.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-14.1 | deux tests échouent et un fil demande une modification | je sélectionne un test et le fil, retire le journal et prépare le brouillon | seuls le test choisi, la demande et leurs sources restent, rien n’est encore envoyé ou publié |
| AC-14.2 | la révision distante change ou un commentaire demande une action sensible | je valide le brouillon | le changement de révision exige une nouvelle lecture et les textes externes restent des citations sans permission supplémentaire |
| AC-14.3 | j’ai envoyé la demande, le test local passe et la nouvelle CI n’est pas terminée | je reviens sur la fiche après une reconnexion | le succès local et le résultat distant sont séparés, aucun nouvel envoi ni marquage automatique de résolution |

**SC-014 · Test indépendant** — Une sélection de deux éléments sur trois devient un seul brouillon puis un seul tour après validation. Sans autre accord, zéro commentaire, push, résolution ou fusion.

**Repères** — [T3 Code · Suivi depuis le fil lié](https://t3.codes/docs/source-control) · [Synara · Mise en contexte d’une correction de CI](https://www.trysynara.com/docs/workflows/pull-requests) · [Paradev · Retour à l’agent ou nouvel espace](https://docs.paradev.com/pull-requests).

[Découpage](tasks.md#us14) · [Contrat](contracts/github.md#us14) · [Recette](quickstart.md#us14)

<a id="us15"></a>

## US15 · Publier un brouillon et compléter la PR · P1

En tant que développeur prêt à faire relire son travail, je veux vérifier les changements et la destination avant publication afin d’ouvrir ou de mettre à jour une seule PR.

**Pourquoi maintenant** — Une branche peut avoir été poussée même lorsque la création du brouillon échoue. Rejouer le tout crée un risque de doublon.

**FR-015** — L’aperçu doit détailler dépôt, base, branche source, fichiers, commit prévu, visibilité et effets. La mise à jour d’une branche existante et le passage du brouillon à prêt exigent chacun un accord distinct.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-15.1 | la publication est disponible et le worktree est stable | je confirme la création d’un brouillon | le reçu distingue commit, push et PR créée, la fiche lie sa véritable URL et affiche le dernier commit distant |
| AC-15.2 | la publication est désactivée, le diff change ou seule une page de comparaison est retournée | j’ouvre le résultat | le blocage ou le lien de création est explicite et aucune PR inexistante n’est annoncée |
| AC-15.3 | le push réussit et la création de PR échoue | je recharge, retrouve la branche et reprends cette seule étape | aucun second commit ni push n’est créé, un correctif ultérieur ne peut avancer la branche qu’après nouvelle confirmation et sans réécriture |

**SC-015 · Test indépendant** — Sur une publication interrompue entre push et création, le résultat final contient une branche, un commit initial et une seule PR vérifiée, toujours en brouillon avant accord.

**Repères** — [T3 Code · Création et suivi de PR](https://t3.codes/docs/source-control) · [Synara · Espace GitHub et gestion de PR](https://www.trysynara.com/docs/workflows/pull-requests) · [Paradev · Création depuis les changements](https://docs.paradev.com/diff-viewer).

[Découpage](tasks.md#us15) · [Contrat](contracts/github.md#us15) · [Recette](quickstart.md#us15)

<a id="us16"></a>

## US16 · Publier une revue et traiter une discussion · P1

En tant que relectrice, je veux préparer des remarques, les publier ou donner un verdict afin de communiquer une décision vérifiable sur GitHub.

**Pourquoi maintenant** — Une note destinée à l’agent ne doit jamais devenir une prise de position publique implicite.

**FR-016** — Une revue publique doit avoir un aperçu séparé avec compte, PR, révision, commentaires sélectionnés et verdict. Répondre, résoudre ou rouvrir une discussion demande une action explicite et autorisée.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-16.1 | un brouillon privé et deux notes destinées à GitHub coexistent | je demande des modifications avec les deux notes après aperçu | seules ces notes figurent dans la revue publiée sous le compte affiché, le brouillon privé reste inchangé |
| AC-16.2 | je suis l’auteur, je n’ai pas les droits ou une ligne est devenue obsolète | je choisis un verdict ou une résolution interdite | l’action concernée est bloquée, le commentaire reste éditable et le motif est affiché |
| AC-16.3 | l’accusé de publication ou de résolution est perdu | je reviens sur la PR | le serveur est relu, une action confirmée apparaît une seule fois et un état indéterminé interdit le renvoi aveugle |

**SC-016 · Test indépendant** — Pour les trois verdicts commentaire, approbation et changements demandés, les seuls contenus visibles à distance sont ceux de l’aperçu confirmé. Une résolution n’altère aucun autre fil.

**Repères** — [T3 Code · Revue de pull request](https://t3.codes/docs/source-control) · [Synara · Retours et approbation](https://www.trysynara.com/docs/workflows/pull-requests) · [Paradev · Actions de revue](https://docs.paradev.com/pull-requests).

[Découpage](tasks.md#us16) · [Contrat](contracts/github.md#us16) · [Recette](quickstart.md#us16)

<a id="us17"></a>

## US17 · Fusionner en squash sur une tête vérifiée · P1

En tant que mainteneur, je veux vérifier les règles et le commit exact avant une fusion afin de conserver un seul commit cohérent sur la cible.

**Pourquoi maintenant** — Appliquer localement un changement et fusionner une PR ont des effets différents. Une nouvelle tête doit invalider mon consentement.

**FR-017** — Une commande dédiée doit relire les règles, les contrôles requis, les conflits, les revues, la base et la tête. Elle doit proposer le squash avec message relu et respecter toute file obligatoire de la forge.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-17.1 | une PR prête est autorisée et toutes les conditions sont satisfaites | je vérifie le résumé et confirme le squash | le résultat indique le commit fusionné ou la position en file, jamais une fusion avant sa confirmation distante |
| AC-17.2 | la tête ou la base change, une exigence est inconnue ou le squash est interdit | je confirme l’ancien récapitulatif | l’opération s’arrête, je vois le motif et aucune autre stratégie n’est sélectionnée |
| AC-17.3 | la connexion tombe à la confirmation | je rouvre la PR | l’état distant est relu avant une autre action, aucune branche n’est supprimée et aucune fusion n’est répétée |

**SC-017 · Test indépendant** — Une PR de trois commits admissible aboutit à un seul commit sur la cible. Les cas périmé, interdit, en attente ou inconnu n’affichent jamais « fusionnée ».

**Repères** — [T3 Code · Fusion et files de PR](https://t3.codes/docs/source-control) · [Synara · Revérification avant fusion](https://www.trysynara.com/docs/workflows/pull-requests) · [Paradev · Squash et file de fusion](https://docs.paradev.com/pull-requests).

[Découpage](tasks.md#us17) · [Contrat](contracts/github.md#us17) · [Recette](quickstart.md#us17)

<a id="us18"></a>

## US18 · Gérer une pile de PR dépendantes · P2

En tant que mainteneuse d’une évolution en plusieurs étapes, je veux lire et faire avancer les PR dans l’ordre afin d’éviter de fusionner une couche sur la mauvaise base.

**Pourquoi maintenant** — Les dépendances externes, les branches renommées et les contrôles par couche rendent une fusion groupée risquée.

**FR-018** — La vue doit distinguer pile déclarée et parenté déduite, afficher base et dépendances par couche, proposer une PR enfant puis guider les mises à jour de base et fusions une par une.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-18.1 | trois PR A, B et C sont empilées et A échoue | j’ouvre C | la chaîne et le blocage de A sont visibles, aucune couche dépendante n’est proposée à la fusion |
| AC-18.2 | A vient d’être fusionnée en squash | je prépare la mise à jour de la base de B | un nouvel aperçu explicite l’impact sur le diff, une réécriture nécessaire bloque le parcours et aucun push forcé n’est émis |
| AC-18.3 | la parenté est cyclique, ambiguë ou change pendant mon absence | je reviens à la pile | les relations incertaines sont isolées, les reçus précédents restent disponibles et les opérations attendent la correction du lien |

**SC-018 · Test indépendant** — Sur une pile de trois PR dont la première est bloquée, zéro fusion aval. Après son traitement, la deuxième est revalidée avec sa nouvelle base et la troisième reste indépendante de cet accord.

**Repères** — [T3 Code · Piles GitHub](https://t3.codes/docs/source-control) · [Synara · Plusieurs PR liées dans un chat](https://www.trysynara.com/docs/workflows/pull-requests) · [Paradev · Dépendances et blocages par couche](https://docs.paradev.com/pull-requests).

[Découpage](tasks.md#us18) · [Contrat](contracts/github.md#us18) · [Recette](quickstart.md#us18)
