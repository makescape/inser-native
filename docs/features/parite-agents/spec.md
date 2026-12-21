# Inser Agents · Du premier tour à la revue partagée

**48 user stories proposées · 8 lots · 144 scénarios d’acceptation · 15 décembre 2026**

Le premier résultat à livrer est une correction vérifiable depuis le fil. Une développeuse voit un contrôle GitHub échouer, retrouve le bon worktree, joint les lignes concernées et guide l’agent. Elle vérifie le nouveau diff et la CI du bon commit avant de décider de publier.

[Comparatif source](../../reviews/2026-12-15-comparatif-agents.md) · [Plan de livraison](plan.md) · [Analyse de cohérence](analyse.md) · [Checklist des exigences](checklists/requirements.md)

## Par où commencer

1. **Premier incrément autonome** — [US01 · Guider le tour en cours](001-pilotage/spec.md#us01). Vérifier le refus sur un moteur incompatible et la coupure après admission avant d’élargir aux autres commandes.
2. **Revue privée** — [US07](002-contexte-revue/spec.md#us07) · [US08](002-contexte-revue/spec.md#us08) · [US09](002-contexte-revue/spec.md#us09) · [US10](002-contexte-revue/spec.md#us10). Joindre deux plages et une erreur, retirer une note et rouvrir le brouillon après relance.
3. **Boucle GitHub en lecture** — [US11](003-github/spec.md#us11) · [US12](003-github/spec.md#us12) · [US13](003-github/spec.md#us13) · [US14](003-github/spec.md#us14). Partir de la PR liée au worktree, faire corriger un échec choisi et séparer test local, CI distante et publication.
4. **Démonstration comparative** — [US30](005-orchestration/spec.md#us30) · [US31](005-orchestration/spec.md#us31) · [US32](005-orchestration/spec.md#us32). Une consigne, trois moteurs, trois worktrees à la même révision. Comparer les diffs, preuves, durées et coûts, puis appliquer une seule variante.

## État au 17 décembre 2026

La candidate int68, squashée sur `main` (`963e543`), couvre US01 à US48. Le travail mobile déjà recetté (association côté poste, clients iPhone, iPad et Android, non publiés) suit dans `20fb44a`. Sur les 29 parcours du comparatif, inser compte 18 🟢, 9 🟡 et 2 🔴. Windows est en standby et l’application mobile est reportée. Le [lot 09](009-suite-int68/spec.md) reprend les parcours encore partiels et la dette relevée. Il suit le programme initial et n’entre pas dans le total des 48 US.

## Dossiers de livraison

| Lot | User stories | P0 | P1 | P2 | Préparation technique | Exécution | OpenTrack |
|---|---|---:|---:|---:|---|---|---|
| [01 · Piloter un tour et reprendre le fil](001-pilotage/spec.md) | US01 à US06 | 3 | 3 | 0 | [Étude](001-pilotage/research.md) · [Plan](001-pilotage/plan.md) · [Données](001-pilotage/data-model.md) · [Contrats](001-pilotage/contracts/pilotage.md) | [Tâches](001-pilotage/tasks.md) · [Recette](001-pilotage/quickstart.md) | [DEV-INS-17](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-17) |
| [02 · Du code au brouillon de revue](002-contexte-revue/spec.md) | US07 à US10 | 4 | 0 | 0 | [Étude](002-contexte-revue/research.md) · [Plan](002-contexte-revue/plan.md) · [Données](002-contexte-revue/data-model.md) · [Contrats](002-contexte-revue/contracts/references.md) | [Tâches](002-contexte-revue/tasks.md) · [Recette](002-contexte-revue/quickstart.md) | [DEV-INS-18](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-18) |
| [03 · Terminer une revue GitHub](003-github/spec.md) | US11 à US18 | 4 | 3 | 1 | [Étude](003-github/research.md) · [Plan](003-github/plan.md) · [Données](003-github/data-model.md) · [Contrats](003-github/contracts/github.md) | [Tâches](003-github/tasks.md) · [Recette](003-github/quickstart.md) | [DEV-INS-19](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-19) |
| [04 · Préparer et vérifier les environnements](004-environnements/spec.md) | US19 à US26 | 0 | 7 | 1 | [Étude](004-environnements/research.md) · [Plan](004-environnements/plan.md) · [Données](004-environnements/data-model.md) · [Contrats](004-environnements/contracts/environnements.md) | [Tâches](004-environnements/tasks.md) · [Recette](004-environnements/quickstart.md) | [DEV-INS-20](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-20) |
| [05 · Déléguer et comparer des solutions](005-orchestration/spec.md) | US27 à US33 | 1 | 5 | 1 | [Étude](005-orchestration/research.md) · [Plan](005-orchestration/plan.md) · [Données](005-orchestration/data-model.md) · [Contrats](005-orchestration/contracts/orchestration.md) | [Tâches](005-orchestration/tasks.md) · [Recette](005-orchestration/quickstart.md) | [DEV-INS-21](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-21) |
| [06 · Retrouver son travail et connecter ses outils](006-activite/spec.md) | US34 à US38 | 0 | 5 | 0 | [Étude](006-activite/research.md) · [Plan](006-activite/plan.md) · [Données](006-activite/data-model.md) · [Contrats](006-activite/contracts/activite.md) | [Tâches](006-activite/tasks.md) · [Recette](006-activite/quickstart.md) | [DEV-INS-22](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-22) |
| [07 · Continuer en arrière-plan et automatiser](007-services/spec.md) | US39 à US43 | 0 | 0 | 5 | [Étude](007-services/research.md) · [Plan](007-services/plan.md) · [Données](007-services/data-model.md) · [Contrats](007-services/contracts/services.md) | [Tâches](007-services/tasks.md) · [Recette](007-services/quickstart.md) | [DEV-INS-23](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-23) |
| [08 · Continuer ailleurs et partager un résultat](008-distance-partage/spec.md) | US44 à US48 | 0 | 0 | 5 | [Étude](008-distance-partage/research.md) · [Plan](008-distance-partage/plan.md) · [Données](008-distance-partage/data-model.md) · [Contrats](008-distance-partage/contracts/partage.md) | [Tâches](008-distance-partage/tasks.md) · [Recette](008-distance-partage/quickstart.md) | [DEV-INS-24](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-24) |
| **Total** | **48** | **12** | **23** | **13** | | | **8 lots** |
| [09 · Passer au vert sur Mac et solder la dette](009-suite-int68/spec.md) | US49 à US93 | 2 | 25 | 18 | [Étude](009-suite-int68/research.md) · [Plan](009-suite-int68/plan.md) · [Contrats amont](009-suite-int68/contracts/amont-orcharness.md) | [Tâches](009-suite-int68/tasks.md) · [Recette](009-suite-int68/quickstart.md) | [DEV-INS-84](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-84) |

Les priorités expriment un ordre produit proposé. **P0** couvre le contrôle d’un tour et la revue privée d’une PR. **P1** couvre la livraison courante, le travail parallèle et l’organisation quotidienne. **P2** rassemble les extensions nécessitant un hôte, un client ou un contrat supplémentaire. La priorité ne vaut ni estimation ni promesse de compatibilité. L’ordre précis des prérequis est dans le [plan](plan.md).

Chaque US porte un besoin, la raison de son rang, une exigence `FR`, trois critères `AC` formulés avec « Étant donné, Quand, Alors », un résultat mesurable `SC` et les guides concurrents associés. Les identifiants sont stables dans les huit lots. Les fiches de recette sont des tests à réaliser lors de l’implémentation.

## Couverture des 12 points orange et des 8 rouges

Les numéros reprennent l’ordre des 29 lignes du [comparatif](../../reviews/2026-12-15-comparatif-agents.md). Le statut décrit le point de départ. Le rouge du navigateur vise spécifiquement la vérification web sur Mac.

| N° | État dans Inser | Parcours du comparatif | US | Résultat attendu |
|---|---|---|---|---|
| 02 | 🟠 Partiel | Retrouver son historique existant | [US34](006-activite/spec.md#us34) | Reprendre un historique CLI sans altérer la source. |
| 05 | 🟠 Partiel | Préparer le travail avant une session | [US35](006-activite/spec.md#us35) · [US36](006-activite/spec.md#us36) | Déléguer un ticket, retrouver une alerte, reporter une échéance. |
| 06 | 🟠 Partiel | Donner du contexte | [US07](002-contexte-revue/spec.md#us07) · [US08](002-contexte-revue/spec.md#us08) | Inspecter le contenu transmis et en retirer une partie. |
| 07 | 🔴 Manque | Modifier une consigne en cours | [US01](001-pilotage/spec.md#us01) | Corriger le tour observé sans l’arrêter. |
| 09 | 🟠 Partiel | Revenir sur un essai | [US05](001-pilotage/spec.md#us05) · [US06](001-pilotage/spec.md#us06) | Choisir l’effet sur le fil et sur la copie de travail. |
| 12 | 🟠 Partiel | Travailler sur plusieurs dépôts dans un fil | [US19](004-environnements/spec.md#us19) | Autoriser et revoir chaque racine séparément. |
| 13 | 🟠 Partiel | Isoler puis préparer l’environnement | [US20](004-environnements/spec.md#us20) · [US21](004-environnements/spec.md#us21) | Relancer le projet puis libérer uniquement la copie validée. |
| 14 | 🔴 Manque | Vérifier le résultat web | [US22](004-environnements/spec.md#us22) · [US23](004-environnements/spec.md#us23) · [US24](004-environnements/spec.md#us24) | Rattacher un serveur, interagir avec la page, joindre une preuve. |
| 15 | 🟠 Partiel | Tester une interface native | [US25](004-environnements/spec.md#us25) · [US26](004-environnements/spec.md#us26) | Choisir une fenêtre ou un appareil virtuel et contrôler la capture. |
| 16 | 🟠 Partiel | Comprendre le diff | [US09](002-contexte-revue/spec.md#us09) | Comparer le dernier tour, une branche, un commit ou les changements locaux. |
| 17 | 🟠 Partiel | Faire plusieurs remarques | [US10](002-contexte-revue/spec.md#us10) | Relire et envoyer plusieurs plages dans un seul message. |
| 19 | 🔴 Manque | Traiter les retours et la CI | [US11](003-github/spec.md#us11) · [US12](003-github/spec.md#us12) · [US13](003-github/spec.md#us13) · [US14](003-github/spec.md#us14) | Relier le bon commit, traiter les échecs et préparer une correction privée. |
| 20 | 🔴 Manque | Valider et fusionner | [US16](003-github/spec.md#us16) · [US17](003-github/spec.md#us17) · [US18](003-github/spec.md#us18) | Publier une revue, contrôler le squash et les dépendances. |
| 22 | 🟠 Partiel | Comparer plusieurs solutions | [US30](005-orchestration/spec.md#us30) · [US31](005-orchestration/spec.md#us31) · [US32](005-orchestration/spec.md#us32) | Comparer des essais de même base et appliquer un seul résultat. |
| 24 | 🔴 Manque | Programmer du travail | [US40](007-services/spec.md#us40) · [US41](007-services/spec.md#us41) | Admettre une seule occurrence pour un horaire ou un événement. |
| 25 | 🟠 Partiel | Connecter des outils | [US37](006-activite/spec.md#us37) · [US38](006-activite/spec.md#us38) | Voir la disponibilité du connecteur, l’autoriser et insérer un prompt. |
| 26 | 🔴 Manque | Piloter le produit depuis un autre agent | [US42](007-services/spec.md#us42) · [US43](007-services/spec.md#us43) | Séparer consultation et actions externes dans Inser. |
| 27 | 🔴 Manque | Quitter l’application et laisser tourner | [US39](007-services/spec.md#us39) | Quitter l’application et retrouver le tour initial. |
| 28 | 🔴 Manque | Piloter les agents à distance | [US44](008-distance-partage/spec.md#us44) · [US45](008-distance-partage/spec.md#us45) | Continuer sur un autre ordinateur, sur le Web ou dans une application mobile. |
| 29 | 🟠 Partiel | Partager les résultats | [US46](008-distance-partage/spec.md#us46) · [US47](008-distance-partage/spec.md#us47) · [US48](008-distance-partage/spec.md#us48) | Versionner, consulter et partager une preuve avec accès révocable. |

## Compléments de la synthèse

La synthèse signalait aussi le relais et l’orchestration en orange. La création de PR, les décisions de plan, le compactage et les limites d’objectif complètent ces parcours. Ces quatre lignes restent hors du décompte des 20 écarts.

| N° | État dans Inser | Parcours du comparatif | US | Résultat attendu |
|---|---|---|---|---|
| 08 | Sous conditions | Changer de moteur ou de compte | [US04](001-pilotage/spec.md#us04) | Vérifier le compte destinataire et ce qui sera réellement transmis. |
| 18 | Option | Créer une PR | [US15](003-github/spec.md#us15) | Distinguer branche publiée, lien de comparaison et brouillon créé. |
| 21 | Option | Déléguer des tâches | [US27](005-orchestration/spec.md#us27) · [US28](005-orchestration/spec.md#us28) · [US33](005-orchestration/spec.md#us33) | Séparer arrêt ciblé, départ des travailleurs et assemblage contrôlé. |
| 23 | Option | Poursuivre un objectif | [US02](001-pilotage/spec.md#us02) · [US03](001-pilotage/spec.md#us03) · [US29](005-orchestration/spec.md#us29) | Contrôler le plan, la pression du contexte et la poursuite d’un objectif. |

Les cinq autres lignes du comparatif restent des acquis à protéger. Préserver le sélecteur de moteur, les quatre volets et fenêtres, le Board et la palette, les mesures d’usage et l’ouverture du bon fichier via Editor. La restauration générale des dispositions de fenêtres, la dictée, les personnages et une offre cloud gérée restent hors de ce programme.

## Méthode et sources

Dossiers rédigés suivant [GitHub Spec Kit · SDD](https://github.github.com/spec-kit/quickstart.html), avec les [étapes de spécification, plan, tâches et analyse](https://github.com/github/spec-kit/blob/main/docs/reference/agentic-sdd.md). La structure est adaptée à `docs/features`. Le [plan commun](plan.md) reprend les règles du dépôt et les décisions de cadrage. Chaque lot possède son étude, son modèle de données et ses contrats. La checklist et l’analyse portent sur l’ensemble pour traiter les dépendances entre lots. Aucun initialiseur, branche, outil supplémentaire ou compte fournisseur n’est requis pour lire ces dossiers.

Point de départ local du comparatif, Inser 0.1.3 sur `e3b841b` avec les modifications présentes dans l’espace de travail. Références publiques relevées le 15 décembre 2026 pour [T3 Code 0.1.16](https://github.com/pingdotgg/t3code/releases/tag/v0.1.16), [Synara 2.3.0](https://www.trysynara.com/changelog) et [Paradev Desktop 2.0.16](https://github.com/ParadevAI/Paradev/releases/tag/desktop-v2.0.16). Leurs guides décrivent des parcours parfois expérimentaux ou soumis à une offre. Les clients concurrents n’ont pas été exécutés. Une référence illustre le comportement voisin indiqué dans son libellé. Les seuils, choix de conception et garanties de chaque US sont des propositions pour Inser.

L’implémentation, la convergence sur tests réels et la [recette de diffusion](../../reviews/2026-12-15-mvp.md) restent séparées de cette spécification.
