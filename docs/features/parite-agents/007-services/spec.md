# Continuer en arrière-plan et automatiser

Lot 07 · Spécification proposée le 15 décembre 2026 · [Périmètre et priorités](../spec.md)

Poursuivre un tour après fermeture, exécuter une règle bornée et piloter Inser depuis un client MCP autorisé.

[Étude](research.md) · [Plan](plan.md) · [Données](data-model.md) · [Contrats](contracts/services.md) · [Tâches](tasks.md) · [Recette](quickstart.md)

## Parcours et dépendances

| Histoire | Priorité | Prérequis fonctionnels |
|---|---|---|
| [US39 · Laisser un tour actif après avoir quitté Inser](spec.md#us39) | P2 | Aucun autre récit |
| [US40 · Programmer une tâche récurrente bornée](spec.md#us40) | P2 | [US39](spec.md#us39) |
| [US41 · Déclencher un travail depuis un événement](spec.md#us41) | P2 | [US40](spec.md#us40) |
| [US42 · Exposer en lecture un serveur MCP d’Inser](spec.md#us42) | P2 | Aucun autre récit |
| [US43 · Créer, suivre et guider une session depuis MCP](spec.md#us43) | P2 | [US42](spec.md#us42), [US01](../001-pilotage/spec.md#us01) |

Les dépendances concernent la livraison. Chaque scénario peut être testé isolément avec les données de la [recette](quickstart.md). Les limites et choix proposés sont précisés dans l’[étude](research.md).

<a id="us39"></a>

## US39 · Laisser un tour actif après avoir quitté Inser · P2

En tant que développeuse qui lance une tâche longue, je veux quitter l’interface et revenir plus tard afin de retrouver le même tour sans le redémarrer.

**Pourquoi maintenant** — Le daemon suit actuellement la durée de vie de l’application. La persistance est un préalable aux échéances hors fenêtre et au rattachement distant.

**FR-039** — Le maintien en arrière-plan doit être un choix explicite par profil. L’utilisateur doit connaître les travaux en cours, les décisions bloquantes, l’état de l’hôte et disposer d’un arrêt contrôlé indépendant.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-39.1 | le mode persistant est activé et le tour 7 travaille | je quitte toutes les fenêtres puis l’application et la rouvre | je retrouve le même tour et les événements manqués une fois, une permission en attente n’a pas été acceptée en mon absence |
| AC-39.2 | le mode est désactivé ou l’hôte est incompatible | je demande à quitter avec un tour actif | l’effet sur les sessions est annoncé, je peux annuler et la fermeture ordinaire conserve le comportement actuel |
| AC-39.3 | l’hôte s’interrompt ou deux clients se reconnectent simultanément | je consulte le fil puis demande un arrêt explicite | un seul propriétaire reprend le profil, les effets incertains restent signalés et les travaux actifs exigent une décision avant arrêt |

**SC-039 · Test indépendant** — Deux fermetures et trois reconnexions sur un profil persistant conservent une seule exécution et une seule occurrence de chaque décision. Le profil ordinaire quitte sans laisser de service actif.

**Repères** — [T3 Code · Service en arrière-plan](https://t3.codes/docs/background-service) · [Synara · Serveur sans interface graphique](https://www.trysynara.com/docs/workflows/headless-server) · [Paradev · Durée de vie des agents et de l’hôte](https://docs.paradev.com/keep-agents-running).

[Découpage](tasks.md#us39) · [Contrat](contracts/services.md#us39) · [Recette](quickstart.md#us39)

<a id="us40"></a>

## US40 · Programmer une tâche récurrente bornée · P2

En tant que responsable de projet, je veux programmer une vérification récurrente afin de retrouver ses résultats et d’arrêter les répétitions inutiles.

**Pourquoi maintenant** — La page historique dépend de méthodes retirées. Une nouvelle règle doit rester compréhensible après une absence ou un changement d’heure.

**FR-040** — La règle doit présenter calendrier, fuseau, trois prochaines occurrences, projet, consigne, moteur, droits limités, plafond, historique et conditions d’arrêt. Je peux tester, activer, suspendre, modifier et archiver.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-40.1 | une règle quotidienne est activée pour un projet | l’échéance survient après fermeture de l’interface | une exécution au plus démarre, son résultat et son coût connu sont consultables et une demande d’accord reste en attente |
| AC-40.2 | l’heure est répétée ou absente, l’hôte était arrêté ou un essai se poursuit | je consulte le prochain départ | le choix de report ou d’omission est affiché, aucun rattrapage en rafale ni chevauchement n’est lancé |
| AC-40.3 | une borne ou le seuil d’échecs est atteint | je modifie puis réactive explicitement la règle | l’historique est conservé par version, la pause n’est pas levée par une simple édition et l’ancienne échéance n’est pas rejouée |

**SC-040 · Test indépendant** — Sur une semaine simulée incluant changement d’heure, arrêt et doublon, le journal explique chaque occurrence et n’admet jamais deux travaux pour le même créneau.

**Repères** — [T3 Code · Planifications du projet](https://t3.codes/docs/project-settings) · [Synara · Historique, récurrence et limites](https://www.trysynara.com/docs/workflows/automations) · [Paradev · Déclencheurs horaires selon l’offre](https://docs.paradev.com/automations).

[Découpage](tasks.md#us40) · [Contrat](contracts/services.md#us40) · [Recette](quickstart.md#us40)

<a id="us41"></a>

## US41 · Déclencher un travail depuis un événement · P2

En tant que responsable d’intégration, je veux filtrer des événements GitHub, Linear, Slack ou un webhook afin de préparer le bon travail une seule fois.

**Pourquoi maintenant** — Les événements peuvent être livrés plusieurs fois ou être produits par l’action qu’ils viennent de déclencher.

**FR-041** — Une source associée doit permettre de définir événement, filtre, destination, données admises et limite d’exécution. Le mode initial prépare un brouillon. Une exécution automatique bornée nécessite une activation distincte.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-41.1 | une règle vise les échecs de CI d’un dépôt et reçoit trois fois le même événement | je consulte son historique | un seul brouillon qualifié apparaît, les répétitions sont identifiées et aucun message n’est publié vers le service source |
| AC-41.2 | un événement hors périmètre, trop ancien, invalide ou issu de la règle elle-même arrive | le service l’examine | le motif de rejet apparaît sans contenu sensible et aucune session n’est ouverte |
| AC-41.3 | le service redémarre entre enregistrement et départ ou une étape échoue | je retrouve l’événement | l’admission est réconciliée avant reprise, les étapes dépendantes restent bloquées et la révocation de la source empêche tout nouveau départ |

**SC-041 · Test indépendant** — Sur trois livraisons identiques et quatre événements non admissibles, une seule préparation est créée. En mode activé, chaque événement admis donne au plus une exécution et zéro boucle.

**Repères** — [T3 Code · Déclenchement par webhook](https://t3.codes/docs/project-settings) · [T3 Code · Enchaînements en Labs](https://t3.codes/docs/workflows) · [Synara · Conditions d’arrêt](https://www.trysynara.com/docs/workflows/automations) · [Paradev · GitHub, Linear et Slack selon l’offre](https://docs.paradev.com/automations).

[Découpage](tasks.md#us41) · [Contrat](contracts/services.md#us41) · [Recette](quickstart.md#us41)

<a id="us42"></a>

## US42 · Exposer en lecture un serveur MCP d’Inser · P2

En tant qu’utilisatrice d’un autre assistant, je veux l’autoriser à consulter des sessions choisies afin de suivre leur progression sans copier leur historique.

**Pourquoi maintenant** — Le client MCP consomme des outils tiers. Exposer des données Inser demande un serveur avec sa propre liste d’autorisations.

**FR-042** — Le serveur local doit être désactivé par défaut. Je peux nommer un client, sélectionner projets et informations consultables, fixer une durée, voir les accès et révoquer sans arrêter les sessions.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-42.1 | le client X reçoit la lecture des métadonnées du projet A | il liste les sessions puis demande le statut d’une session autorisée | seuls les identifiants et résumés admis de A sont visibles, sans contenu complet ni droit d’agir |
| AC-42.2 | X demande un projet exclu, un historique non accordé ou une mutation | j’inspecte le journal | l’accès est refusé sans divulguer l’existence d’un autre projet et la raison est consultable localement |
| AC-42.3 | je révoque X pendant une lecture paginée | le client poursuit ou se reconnecte | la page suivante est refusée, les autres clients conservent leur périmètre et les agents en cours ne sont pas interrompus |

**SC-042 · Test indépendant** — Deux clients limités à des projets disjoints ne voient aucune donnée croisée. Après révocation, toute nouvelle lecture du client concerné échoue, y compris avec un ancien curseur.

**Repères** — [T3 Code · Outils pour agents externes](https://t3.codes/docs/outside-agents) · [Synara · Projets et autorisations MCP externes](https://www.trysynara.com/docs/workflows/external-mcp) · [Paradev · Serveur MCP de Paradev](https://docs.paradev.com/mcp-server).

[Découpage](tasks.md#us42) · [Contrat](contracts/services.md#us42) · [Recette](quickstart.md#us42)

<a id="us43"></a>

## US43 · Créer, suivre et guider une session depuis MCP · P2

En tant que développeur qui coordonne plusieurs assistants, je veux autoriser des commandes précises depuis un client externe afin de lancer et corriger un travail sans lui confier tout le poste.

**Pourquoi maintenant** — Une autorisation de lecture ne suffit pas pour engager un coût, envoyer un message ou interrompre un travail.

**FR-043** — Chaque action de création, envoi, guidage ou arrêt doit nécessiter une portée dédiée, un projet autorisé et une décision locale selon l’action. Le client obtient un reçu et peut en suivre l’état.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-43.1 | un client autorisé propose une session et je valide sa création | il suit son état puis propose un guidage pour le tour observé | une seule session démarre, la provenance est visible et la consigne vise ce seul tour après accord |
| AC-43.2 | le tour se termine, le plafond est atteint ou le client demande une permission qu’il ne possède pas | il tente la commande | elle est refusée sans bascule vers une autre action, aucune approbation locale ne peut être rendue par son demandeur |
| AC-43.3 | la réponse est perdue puis la même demande revient | je consulte son reçu et révoque le client | un effet au plus est observé, un contenu différent sous la même identité est refusé et les demandes en attente expirent |

**SC-043 · Test indépendant** — La répétition de trois demandes identiques n’admet qu’une création. Un client de lecture seule ne crée, ne guide et n’arrête aucune session.

**Repères** — [T3 Code · Outils et limites du contrôle externe](https://t3.codes/docs/outside-agents) · [Synara · Autorisations d’un client externe](https://www.trysynara.com/docs/workflows/external-mcp) · [Paradev · Pilotage des tâches via MCP](https://docs.paradev.com/mcp-server).

[Découpage](tasks.md#us43) · [Contrat](contracts/services.md#us43) · [Recette](quickstart.md#us43)
