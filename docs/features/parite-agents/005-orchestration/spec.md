# Déléguer et comparer des solutions

Lot 05 · Spécification proposée le 15 décembre 2026 · [Périmètre et priorités](../spec.md)

Distinguer sous-agents et travailleurs autonomes, vérifier leurs résultats et retenir une solution reproductible.

[Étude](research.md) · [Plan](plan.md) · [Données](data-model.md) · [Contrats](contracts/orchestration.md) · [Tâches](tasks.md) · [Recette](quickstart.md)

## Parcours et dépendances

| Histoire | Priorité | Prérequis fonctionnels |
|---|---|---|
| [US27 · Arrêter un seul sous-agent](spec.md#us27) | P0 | Aucun autre récit |
| [US28 · Piloter les départs d’un plan de travailleurs](spec.md#us28) | P1 | Aucun autre récit |
| [US29 · Borner et vérifier un objectif persistant](spec.md#us29) | P1 | Aucun autre récit |
| [US30 · Lancer une consigne sur plusieurs moteurs](spec.md#us30) | P1 | Aucun autre récit |
| [US31 · Comparer les preuves de chaque essai](spec.md#us31) | P1 | [US30](spec.md#us30) |
| [US32 · Appliquer une solution et conserver les autres](spec.md#us32) | P1 | [US31](spec.md#us31) |
| [US33 · Vérifier et assembler des contributions complémentaires](spec.md#us33) | P2 | [US28](spec.md#us28) |

Les dépendances concernent la livraison. Chaque scénario peut être testé isolément avec les données de la [recette](quickstart.md). Les limites et choix proposés sont précisés dans l’[étude](research.md).

<a id="us27"></a>

## US27 · Arrêter un seul sous-agent · P0

En tant que développeuse qui suit plusieurs recherches, je veux interrompre une seule délégation inutile afin de laisser finir le parent et les autres enfants.

**Pourquoi maintenant** — Un arrêt global fait perdre du travail utile. Le Kernel fournit déjà une opération ciblée à vérifier par moteur.

**FR-027** — L’onglet Agents doit distinguer enfant du tour et travailleur avec session autonome, identifier leur parent, montrer progression et dernier résultat, et limiter l’arrêt ciblé à l’enfant actif observé.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-27.1 | A et B sont des enfants du tour 4 et C est un travailleur autonome | je sélectionne puis arrête A | seul A passe à interrompu après confirmation du moteur, le parent, B et C continuent |
| AC-27.2 | A a terminé ou un nouveau tour réutilise son nom | je confirme depuis une vue ancienne | l’arrêt devient sans effet, la liste est rafraîchie et aucun autre enfant n’est ciblé |
| AC-27.3 | le moteur refuse l’action ou le lien se coupe | je reviens sur l’onglet | le résultat réel ou inconnu est visible, aucun arrêt du parent ne sert de repli et les preuves déjà reçues restent lisibles |

**SC-027 · Test indépendant** — Sur deux enfants et une session autonome, exactement un enfant s’arrête. Zéro arrêt global en cas de refus, de fin concurrente ou de moteur incompatible.

**Repères** — [T3 Code · Délégations et permissions](https://t3.codes/docs/subagents) · [Synara · Navigation et contrôle d’un enfant](https://www.trysynara.com/docs/features/subagents) · [Paradev · Coordinateur et travailleurs](https://docs.paradev.com/orchestration).

[Découpage](tasks.md#us27) · [Contrat](contracts/orchestration.md#us27) · [Recette](quickstart.md#us27)

<a id="us28"></a>

## US28 · Piloter les départs d’un plan de travailleurs · P1

En tant que responsable d’une mission, je veux voir les dépendances et contrôler les prochains départs afin de reprendre seulement les étapes éligibles.

**Pourquoi maintenant** — La liste des travailleurs, l’autorisation d’en créer et les commandes de plan ne sont pas toujours disponibles ensemble.

**FR-028** — La mission doit montrer prérequis, tentative, état réel, worktree et blocage de chaque étape. Même sans l’option Missions, elle doit proposer les commandes du plan réellement disponibles et distinguer la pause des nouveaux départs d’un arrêt pouvant interrompre le coordinateur et ses travailleurs.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-28.1 | A est en cours, B dépend de A et C attend une place | je suspends les départs | A reste suivi, B et C ne démarrent pas et la pause est visible depuis une autre fenêtre |
| AC-28.2 | A échoue pendant la pause | je reprends le plan | C redevient éligible, B reste bloqué avec sa raison et la reprise n’annonce aucun travail sans preuve de départ |
| AC-28.3 | je confirme l’arrêt global après lecture de sa portée puis la connexion tombe | je me reconnecte sur un hôte en lecture seule | les départs et travailleurs en cours sont relus séparément, aucune commande ancienne n’est rejouée et les actions absentes sont expliquées |

**SC-028 · Test indépendant** — Dans le plan à trois étapes, zéro départ pendant la pause et zéro départ dépendant d’un échec. La pause conserve A en cours. L’arrêt global demande un accord distinct qui précise les interruptions possibles.

**Repères** — [T3 Code · Travaux délégués](https://t3.codes/docs/subagents) · [Synara · Coordination et suivi des enfants](https://www.trysynara.com/docs/workflows/agent-gateway) · [Paradev · Répartition entre espaces isolés](https://docs.paradev.com/orchestration).

[Découpage](tasks.md#us28) · [Contrat](contracts/orchestration.md#us28) · [Recette](quickstart.md#us28)

<a id="us29"></a>

## US29 · Borner et vérifier un objectif persistant · P1

En tant que responsable du budget, je veux fixer une cible mesurable et une limite de poursuite afin d’éviter une boucle de travail sans preuve de progrès.

**Pourquoi maintenant** — La pause et la reprise existent selon le profil. Une fin de tour ne prouve pas l’atteinte de l’objectif.

**FR-029** — L’objectif doit indiquer sa condition de réussite, les limites réellement imposées par l’hôte, la consommation connue, le dernier contrôle et un motif d’arrêt. Un objectif suspendu ne redémarre jamais seul.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-29.1 | un objectif prévoit un test et au plus deux continuations | le premier contrôle échoue puis le second passe sur la version attendue | la preuve est rattachée à cette version et aucune continuation supplémentaire ne part |
| AC-29.2 | le quota est atteint ou le prix est inconnu | je consulte les limites | la borne applicable arrête les nouveaux départs, le coût absent reste inconnu et aucun plafond monétaire non garanti n’est vendu comme ferme |
| AC-29.3 | je ferme pendant une pause ou l’option est désactivée sur le nouvel hôte | je consulte le fil puis demande une reprise | le statut réel est relu, les limites manquantes sont expliquées et le changement de cible exige un nouvel accord |

**SC-029 · Test indépendant** — Pour un succès, un plafond atteint et une pause après redémarrage, zéro continuation au-delà de la borne et zéro objectif réussi sans preuve sur la bonne version.

**Repères** — [T3 Code · Objectifs et reprise selon le moteur](https://t3.codes/docs/composer) · [Synara · Objectif persistant et blocages](https://www.trysynara.com/docs/features/thread-goals) · [Paradev · Coordination des tâches](https://docs.paradev.com/orchestration).

[Découpage](tasks.md#us29) · [Contrat](contracts/orchestration.md#us29) · [Recette](quickstart.md#us29)

<a id="us30"></a>

## US30 · Lancer une consigne sur plusieurs moteurs · P1

En tant que développeuse hésitant entre trois modèles, je veux les lancer depuis une même révision afin d’obtenir des solutions comparables sans répéter la préparation.

**Pourquoi maintenant** — Le multipanneau existe déjà. Ce qui manque est la garantie d’un point de départ commun et de copies indépendantes.

**FR-030** — Je dois pouvoir choisir deux à quatre couples moteur et modèle, voir compte, consigne, pièces, base et limites, puis confirmer une seule fois la création d’un worktree par essai.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-30.1 | trois moteurs éligibles et une base propre sont sélectionnés | je lance la comparaison | trois essais distincts portent la même consigne validée et la même révision initiale, chacun écrit uniquement dans sa copie |
| AC-30.2 | la branche avance, le dossier a des changements non inclus ou une pièce est incompatible | je prépare le départ | la révision et les exclusions sont explicites, les conditions divergentes demandent une nouvelle décision et aucune pièce n’est retirée silencieusement |
| AC-30.3 | un lancement échoue et j’ai double-cliqué | je rouvre le groupe puis relance uniquement cet essai | les deux autres continuent une seule fois, le nouvel essai réutilise la base figée et garde le lien vers la tentative précédente |

**SC-030 · Test indépendant** — Un lancement à trois moteurs crée trois copies distinctes à base identique. Un échec puis une reprise ciblée ne redémarrent aucun des deux succès.

**Repères** — [T3 Code · Départ groupé avec plusieurs modèles](https://t3.codes/docs/thread-sidebar) · [Synara · Agents parallèles isolés](https://www.trysynara.com/docs/workflows/parallel-agents) · [Paradev · Même consigne répétée ou lancée par CLI](https://docs.paradev.com/recipes/race-agents).

[Découpage](tasks.md#us30) · [Contrat](contracts/orchestration.md#us30) · [Recette](quickstart.md#us30)

<a id="us31"></a>

## US31 · Comparer les preuves de chaque essai · P1

En tant que relecteur, je veux comparer diffs, tests, durée et coût de chaque solution afin de choisir sur des résultats observables.

**Pourquoi maintenant** — Le coût le plus bas n’est pas significatif si le test diffère ou si le tarif est inconnu.

**FR-031** — La comparaison doit afficher la base, le modèle réellement utilisé, les changements, la commande de vérification, son résultat et sa version, la durée et les coûts connus ou estimés par tentative.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-31.1 | trois essais ont produit des diffs et deux ont exécuté le même test | j’ouvre la comparaison | les colonnes sont alignées sur la même base, chaque diff et résultat s’ouvre et le troisième test est indiqué comme non exécuté |
| AC-31.2 | un coût manque, une commande diffère ou la copie change après le test | je trie les essais | aucune valeur inconnue n’est assimilée à zéro et les résultats incompatibles ou périmés sont signalés sans classement trompeur |
| AC-31.3 | un essai échoue et je relance Inser | je retrouve le groupe | les preuves précédentes, les durées disponibles et l’état incomplet restent consultables sans relancer de test payant |

**SC-031 · Test indépendant** — Les trois colonnes renvoient à leur propre révision. Un tarif absent, un test non exécuté et un résultat devenu ancien produisent trois indications différentes.

**Repères** — [T3 Code · Coûts et usage](https://t3.codes/docs/usage) · [Synara · Mesure par modèle et projet](https://www.trysynara.com/docs/features/usage-analytics) · [Paradev · Comparaison des essais](https://docs.paradev.com/recipes/race-agents) · [Paradev · Usage des agents](https://docs.paradev.com/usage).

[Découpage](tasks.md#us31) · [Contrat](contracts/orchestration.md#us31) · [Recette](quickstart.md#us31)

<a id="us32"></a>

## US32 · Appliquer une solution et conserver les autres · P1

En tant que mainteneuse, je veux retenir un essai après revue de son diff afin d’intégrer le bon résultat sans sacrifier les autres pistes.

**Pourquoi maintenant** — Un choix dans un comparatif ne doit pas écrire dans le projet sans une seconde décision.

**FR-032** — La sélection du favori est réversible. L’application locale doit présenter la copie, le point de sauvegarde et le projet cible, vérifier leur actualité et laisser chaque autre essai intact.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-32.1 | trois essais sont terminés et B a réussi le test attendu | je sélectionne B puis confirme l’application locale du diff relu | seuls les changements de B s’appliquent, A et C restent consultables et aucun push ne part |
| AC-32.2 | le projet cible ou B a évolué depuis la revue | je valide l’ancien aperçu | la confirmation est invalidée, les écarts sont montrés et une nouvelle revue est exigée |
| AC-32.3 | le résultat de l’application est incertain | je rouvre le groupe | l’état des fichiers et le reçu sont confrontés avant tout nouvel essai, la récupération est proposée sans nettoyage des variantes |

**SC-032 · Test indépendant** — Après sélection de B parmi trois solutions, le projet correspond au seul diff accepté. Les deux autres versions restent récupérables et une confirmation dupliquée ne réapplique rien.

**Repères** — [T3 Code · Revue des changements](https://t3.codes/docs/diffs) · [Synara · Responsable de l’intégration](https://www.trysynara.com/docs/workflows/parallel-agents) · [Paradev · Choix d’un résultat](https://docs.paradev.com/recipes/race-agents).

[Découpage](tasks.md#us32) · [Contrat](contracts/orchestration.md#us32) · [Recette](quickstart.md#us32)

<a id="us33"></a>

## US33 · Vérifier et assembler des contributions complémentaires · P2

En tant que responsable de mission, je veux réunir les contributions compatibles dans une copie de revue afin de vérifier leur interaction avant intégration.

**Pourquoi maintenant** — Une mission produit plusieurs changements complémentaires. L’ancienne commande d’assemblage n’est plus disponible sur le Kernel étudié.

**FR-033** — Une proposition versionnée doit lister les prérequis, tentatives retenues, contrôles et limites globales garanties. L’assemblage doit se faire dans une copie isolée sans application implicite au projet.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-33.1 | A et B ont réussi, C dépend de leur code | je valide la proposition et la copie intermédiaire passe les contrôles | C reçoit l’état assemblé vérifié, les sources sont inchangées et une preuve identifie chaque contribution |
| AC-33.2 | B entre en conflit, dépasse une borne ou échoue | je demande une nouvelle tentative de B | les dépendants restent bloqués, la tentative précédente reste lisible et un nouveau résultat invalide la proposition antérieure |
| AC-33.3 | l’hôte ne sait pas assembler ou la connexion tombe après création de la copie | je reviens sur la mission | le mode manuel ou la copie retrouvée est explicite, aucun appel retiré, second assemblage ou changement du projet n’a lieu |

**SC-033 · Test indépendant** — Une mission à deux producteurs et un dépendant exécute ce dernier seulement sur une copie de leur code vérifié. Un conflit ou un budget obligatoire indisponible bloque le départ.

**Repères** — [T3 Code · Délégations par environnement](https://t3.codes/docs/subagents) · [Synara · Intégrateur et preuves des agents](https://www.trysynara.com/docs/workflows/agent-gateway) · [Paradev · Répartition du travail](https://docs.paradev.com/orchestration).

[Découpage](tasks.md#us33) · [Contrat](contracts/orchestration.md#us33) · [Recette](quickstart.md#us33)
