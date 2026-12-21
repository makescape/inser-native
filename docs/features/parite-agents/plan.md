# Plan de livraison · Inser Agents

[Couverture et huit lots](spec.md) · [Analyse de cohérence](analyse.md) · [Checklist](checklists/requirements.md)

**Objectif de la première livraison** — Dans une session liée à une PR GitHub, guider un tour actif, préparer une correction à partir d’un échec précis et vérifier la bonne révision avant toute publication. La version d’Inser et sa distribution suivent leur [recette propre](../../reviews/2026-12-15-mvp.md).

## Décisions de cadrage proposées

| Question | Choix pour Inser | Effet vérifiable |
|---|---|---|
| Que signifie la parité ? | Une action est réalisable depuis le produit sur la plateforme annoncée. | Une option masquée, une CLI manuelle ou une page externe seule ne valide pas un parcours intégré. |
| Quelle forge en premier ? | GitHub, d’abord en lecture, sur le dépôt réel de la session. | Le premier incrément ne pousse, ne commente et ne fusionne rien. |
| Où retrouver les demandes ? | Une projection du Board, réutilisée par la palette et les notifications. | Une décision résolue disparaît de toutes les vues. |
| Comment revenir en arrière ? | Conserver la source lors d’une variante et séparer historique, fichiers et effets distants. | Une reprise après coupure ne répète pas la dernière mutation. |
| Combien de moteurs comparer ? | Deux à quatre variantes en tenant compte des places et des quatre volets disponibles. | Chaque départ garantit la même base et des fichiers indépendants. |
| Quelle surface web et mobile ? | GPUI natif sur le poste, prototype de rendu hors processus, clients compagnons dédiés. | Démonstration sur chaque cible. Un navigateur externe reste un repli. |
| Qui peut agir en arrière-plan ? | Propriétaire explicite du profil et clients disposant de droits limités. | Aucun privilège étendu par une simple reconnexion, une règle ou un document. |

## Séquence de livraison

Les lignes donnent une proposition d’ordonnancement. Chaque US précise ses seuls prérequis fonctionnels. Les travaux indépendants peuvent être vérifiés en parallèle avec des doubles. Les numéros de tâches identifient le lot et le périmètre à couvrir, sans fixer la date de livraison.

| Priorité | Incrément | US | Preuve à fournir |
|---|---|---|---|
| P0 | Contrôle direct | [US01](001-pilotage/spec.md#us01) · [US02](001-pilotage/spec.md#us02) · [US03](001-pilotage/spec.md#us03) · [US27](005-orchestration/spec.md#us27) | Corriger une consigne, revoir le plan ou interrompre un enfant sans agir sur un autre tour. |
| P0 | Contexte et revue | [US07](002-contexte-revue/spec.md#us07) · [US08](002-contexte-revue/spec.md#us08) · [US09](002-contexte-revue/spec.md#us09) · [US10](002-contexte-revue/spec.md#us10) | Retrouver un lot de remarques modifiable après relance. |
| P0 | Correction de PR | [US11](003-github/spec.md#us11) · [US12](003-github/spec.md#us12) · [US13](003-github/spec.md#us13) · [US14](003-github/spec.md#us14) | Une seule demande privée pour les éléments sélectionnés et une CI liée au bon commit. |
| P1 | Reprise | [US04](001-pilotage/spec.md#us04) · [US05](001-pilotage/spec.md#us05) · [US06](001-pilotage/spec.md#us06) | Connaître les omissions du relais et repartir d’un essai sans perdre la source. |
| P1 | Actions GitHub | [US15](003-github/spec.md#us15) · [US16](003-github/spec.md#us16) · [US17](003-github/spec.md#us17) | Une seule action publique par consentement sur la bonne révision. |
| P1 | Vérification locale | [US19](004-environnements/spec.md#us19) · [US20](004-environnements/spec.md#us20) · [US21](004-environnements/spec.md#us21) · [US22](004-environnements/spec.md#us22) · [US23](004-environnements/spec.md#us23) · [US24](004-environnements/spec.md#us24) · [US25](004-environnements/spec.md#us25) | Deux copies actives, deux aperçus distincts, une capture qualifiée et un nettoyage sûr. |
| P1 | Suivi et comparaison | [US28](005-orchestration/spec.md#us28) · [US29](005-orchestration/spec.md#us29) · [US30](005-orchestration/spec.md#us30) · [US31](005-orchestration/spec.md#us31) · [US32](005-orchestration/spec.md#us32) | Comparer trois tentatives malgré un départ manqué, appliquer un choix et préserver les autres. |
| P1 | Organisation | [US34](006-activite/spec.md#us34) · [US35](006-activite/spec.md#us35) · [US36](006-activite/spec.md#us36) · [US37](006-activite/spec.md#us37) · [US38](006-activite/spec.md#us38) | Importer sans doublon et traiter les retours du bon projet. |
| P2 | Livraison avancée | [US18](003-github/spec.md#us18) · [US26](004-environnements/spec.md#us26) · [US33](005-orchestration/spec.md#us33) | Valider séparément une pile de PR, deux appareils virtuels et l’assemblage conditionnel. |
| P2 | Service et intégrations | [US39](007-services/spec.md#us39) · [US40](007-services/spec.md#us40) · [US41](007-services/spec.md#us41) · [US42](007-services/spec.md#us42) · [US43](007-services/spec.md#us43) | Reprendre le journal et prouver l’unicité des effets après une coupure. |
| P2 | Continuité et partage | [US44](008-distance-partage/spec.md#us44) · [US45](008-distance-partage/spec.md#us45) · [US46](008-distance-partage/spec.md#us46) · [US47](008-distance-partage/spec.md#us47) · [US48](008-distance-partage/spec.md#us48) | Une décision mobile et un lien révocable sur une version privée clairement choisie. |

## Contrôle des règles du dépôt

Le cadre applicable reste [CONTRACTS.md](../../../CONTRACTS.md), [PRODUCT.md](../../../PRODUCT.md) et [DESIGN.md](../../../DESIGN.md). Cette adaptation des [modèles Spec Kit](https://github.com/github/spec-kit/tree/main/templates) ne remplace aucune règle du dépôt.

- **Couches** — E/S et processus dans `inser-core`, logique testable dans `inser-agents`, rendu GPUI dans les vues et la coquille. Passer d’une fonctionnalité à l’autre par les [actions](../../../crates/inser-ui/src/actions.rs) et [WorkspaceHandle](../../../crates/inser-ui/src/workspace.rs). Un ajout de contrat reste compatible. Utiliser le runtime existant, limiter le travail sur le thread graphique.
- **Interface** — Libellés anglais et français, identifiants stables, commandes accessibles au clavier, focus rendu à la source, erreur explicite et sens indépendant des couleurs. Vérifier particulièrement les petites largeurs, grandes polices, onglets et fenêtres détachées.
- **Plateformes** — Rust et GPUI sans webview ni dépendance JavaScript dans Inser. Toute nouvelle dépendance demande un besoin démontré et une évaluation de distribution. Les compagnons ne constituent pas une extension implicite du binaire natif.
- **Données** — Aucun exemple contenant un compte, un historique ou un identifiant privé réel. Conserver les préférences et anciens brouillons. Versionner les formats modifiés et éprouver les migrations interrompues. Une lecture indisponible ne doit jamais provoquer l’écrasement par un état vide.
- **Validation** — Un test de logique ou de contrat ciblé précède l’implémentation. Une vue exige une preuve rendue. Un service externe exige une recette autorisée et isolée. Les vérifications locales ne valent pas autorisation de publier.

## Capacités et comportement en cas d’incident

Le [relevé de référence](../../reviews/2026-12-15-comparatif-agents.md) concerne le [Kernel Mac arm64 épinglé](../../../crates/inser-core/src/harness/package.rs#L127-L141) `0.6.1+7ce6881`, RPC 4, et Bash `0.2.0`. Vérifier à chaque connexion les méthodes, les versions de protocole et les options du profil. L’absence de preuve garde une commande nouvelle indisponible. Ne pas déduire une autorisation à partir du seul numéro RPC. Le contrat des méthodes (archive Orcharness `v0.6.1:rpc/src/methods.rs`) et les options du Kernel (archive Orcharness `v0.6.1:kernel/core/src/flags.rs`) sont deux contrôles différents.

Sur le profil observé, `runtime.goal`, `changes.publish`, `changes.rebase` et `missions` sont désactivés. Le Kernel annonce le guidage Codex et Claude, Bash ne l’annonce pas. Les méthodes historiques de planification, de repli automatique de quota, de budget partagé et d’assemblage sont retirées (archive Orcharness `v0.6.1:rpc/src/lib.rs#L44-L60`). Une option ne s’active jamais pour les besoins d’un écran.

1. Identifier profil, hôte, projet, tâche et version pertinente. Ne pas substituer un dossier ou un compte par défaut si la cible manque.
2. Montrer les effets et l’étendue de l’autorisation. Invalider l’aperçu si la cible ou le contenu change. Quand la confirmation est contextuelle, la demander à nouveau.
3. Pour chaque effet non répétable, conserver l’intention et interdire un second départ simultané. Transmettre une clé de répétition seulement si le destinataire la prend en charge.
4. Si la réponse manque, relire la source de vérité. Distinguer refus, succès attesté, succès partiel et résultat indéterminé. Ne jamais annoncer une réussite à partir du seul clic.
5. Conserver les données utiles à une reprise manuelle, sans journaliser de texte privé, identifiant secret ou URL d’autorisation. Ne pas inverser automatiquement un effet distant.

<a id="decision-harness"></a>

## Quand une US exige-t-elle une mise à jour du harness ?

Au début de chaque US, vérifier la capacité sur **le processus qui rend le service**, avec le profil, le moteur et la plateforme visés. Consigner le résultat sur le ticket Inser. Les catégories ci-dessous reprennent les lettres des contrats de chaque lot. Elles indiquent où commencer et ne garantissent pas qu’une fonctionnalité soit déjà utilisable.

| Premier contrôle | US concernées | Décision |
|---|---|---|
| Inser, système ou intégration externe (L, E) | US07, US08, US10, US11, US12, US13, US14, US16, US17, US18, US20, US22, US23, US24, US25, US26, US31, US35, US36, US42, US47 | Commencer dans Inser ou chez le fournisseur concerné. Par exemple, proposer Inser comme serveur MCP en lecture seule (US42) est distinct de la consommation de serveurs MCP par Bash. |
| Appel Kernel décrit (K sans H) | US01, US02, US03, US09, US15, US27, US32, US37, US38, US43 | Prouver l’appel et les refus sur le paquet de référence. Si le contrat suffit, réaliser l’intégration dans Inser. Pour US01, vérifier le guidage du moteur actif et la cible du tour. Ne pas le proposer sur Bash sans annonce correspondante. |
| Garantie complémentaire de l’hôte (K avec H) | US04, US05, US06, US19, US21, US28, US29 | Tester la limite prévue par le contrat. Pour US05 et US06, prouver l’exclusivité de l’édition et la reprise exacte du fil. Pour US28 et US29, distinguer la commande disponible de la permission de l’utiliser. |
| Garantie à établir (H sans K) | US30, US33, US34 | US30 exige une base et une copie isolée par tentative. US33 exige une proposition versionnée, des contrôles et une réservation des plafonds. US34 exige l’accord de l’hôte pour reprendre une session native. Documenter l’écart exact si la solution locale ou le contrat de mission ne suffit pas. |
| Service ou client supplémentaire (S) | US39, US40, US41, US44, US45, US46, US48 | Définir qui détient le profil, les droits et le journal. Ne modifier le harness que pour une garantie manquante démontrée entre le service et la session. |

### Du ticket au paquet

1. **Reproduire dans Inser sur Mac.** Relever pour chaque cible la source du paquet, le commit, `server_version`, `harness_status`, le profil effectif et les méthodes annoncées quand l’inventaire existe. En mode Bash, [le Kernel du même paquet sert les réglages](../../../crates/inser-core/src/harness/mod.rs#L928-L962). Pour une capacité absente, indiquer si elle est désactivée, non intégrée dans Inser ou absente du contrat. Vérifier le [profil de test](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-10) avant tout envoi.
2. **Rattacher la preuve à l’US.** Pour [DEV-INS-8](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-8), [US28](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-52) et [US33](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-57), consulter d’abord le [socle de mission](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-TOAUTH-33), la [vérification](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-TOAUTH-40), l’[intégration](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-TOAUTH-41) et les [plafonds](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-TOAUTH-42). Réutiliser le chantier pertinent. Si aucun ne couvre le manque et qu’une intervention amont est autorisée, créer une US Orcharness liée avec le cas en échec, la capacité attendue, les composants Kernel ou Bash concernés et le comportement de l’ancien client. Réserver le blocage aux seuls critères qui en dépendent.
3. **Modifier le bon dépôt.** Pour un changement du harness, partir d’une copie Git isolée de [makescape/orcharness](https://github.com/makescape/orcharness) sur Mac. Écrire le test du contrat commun, adapter le Kernel, Bash ou les deux selon les responsabilités et régénérer le contrat client si nécessaire. Sur Ubuntu, valider la même révision et le paquet Linux dans un espace séparé. Construire et vérifier les paquets natifs sur leurs cibles selon le guide Orcharness (archive Orcharness `9a6a084:docs/agents/release.md#L42-L47`). Mac et Linux livrent Kernel et Bash ensemble, Windows livre le Kernel seul pour les versions étudiées.
4. **Intégrer une version candidate dans Inser.** Sur des profils jetables, essayer le paquet par `INSER_HARNESS_PACKAGE`, avec des dossiers distincts `ORCHARNESS_KERNEL_DATA` et `ORCHARNESS_BASH_DATA`. Vérifier le [contrat transmis](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-11) et [la compatibilité avant activation](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-12). Tester chaque exécutable annoncé, les échanges entre processus, le refus de version, l’interruption, la reprise des sessions et la restauration du paquet et des données sauvegardées. Une [migration depuis RPC 2](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-13) suit sa propre recette.
5. **Décider de la diffusion.** Réunir les résultats par plateforme dans [DEV-INS-15](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-15). Une version publiée et vérifiée peut ensuite être épinglée dans [Inser](../../../crates/inser-core/src/harness/package.rs#L127-L141) avec sa cible, sa taille et son empreinte. Préserver la priorité du [choix manuel valide](../../../crates/inser-core/src/harness/package.rs#L1124-L1134). Garder la commande indisponible sur les versions incompatibles. Publier, déployer ou modifier un profil utilisateur nécessite une demande explicite.

### Deux couples de versions vérifiés sur Mac

| Provenance | Kernel | Bash | Ce que montre la vérification |
|---|---|---|---|
| Version publique épinglée (archive Orcharness `v0.6.1`) | `0.6.1+7ce6881` | `0.2.0` | RPC 4 pour les deux. Bash n’annonce pas les protocoles MCP, compositeur et session sans projet. |
| Paquet manuel issu de 9a6a084 (archive Orcharness `9a6a084c4762`) | `0.6.8+9a6a084` | `0.5.2` (archive Orcharness `9a6a084:bash/Cargo.toml#L1-L5`) | RPC 4 pour les deux. Bash annonce `mcpProtocol`, `composerProtocol` et `noProjectProtocol` à 1. Le Kernel annonce `harness_mcp_gateway` et `harness_engine_account_home`. |

Les versions des deux exécutables sont indépendantes. Remplacer isolément l’un d’eux risque de casser une fonction partagée. La [recette sur copies](../../reviews/2026-12-15-revue-opentrack-inser.md#recette-paquets-mac) précise les scénarios prouvés et ceux qui restent ouverts.

## Seuil de sortie

Chaque US satisfait trois AC, son résultat SC, les tests de son lot et les contrôles transversaux applicables. Une dépendance externe non disponible est signalée comme non vérifiée. Livrer séparément un incrément partiel reste possible si sa limite est nommée. La [checklist](checklists/requirements.md) distingue la qualité de la spécification de la recette du produit.
