# Revue des tickets Inser antérieurs au comparatif · 15 décembre 2026

**Un ticket clôturé, trois recadrés et douze conservés ouverts sans modification dans OpenTrack.** La revue porte sur les 15 tickets initiaux et le chantier parent DEV-INS-9. Les huit lots et les [48 nouvelles US](../features/parite-agents/analyse.md) sont suivis séparément.

- [DEV-INS-4](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-4) est passé à `done` avec les résultats des trois essais sur deux volumes. La [procédure](../../RELEASE.md#L291-L361) est dans l’arbre de travail local.
- [DEV-INS-10](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-10), [DEV-INS-13](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-13) et [DEV-INS-15](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-15) restent en attente avec des critères révisés sur l’isolation des essais, la reprise sur copie et les mises à jour de Kernel et Bash.
- Les douze autres restent en attente pour la distribution (1, 2, 3, 5, 6), les missions (7, 8), le chantier parent (9), le contrat et l’activation (11, 12) et les noms visibles (14, 16).

**Priorité proposée avant toute nouvelle version du harness.** Traiter d’abord le remplacement d’un paquet valide par un candidat incompatible dans DEV-INS-12, fiabiliser le contrôle du contrat dans DEV-INS-11 et vérifier le profil effectif dans DEV-INS-10. Ces prérequis conditionnent la valeur de la recette de DEV-INS-15. Les priorités enregistrées dans OpenTrack sont inchangées.

## Distribution et mises à jour

| Ticket | Preuve et écart | Pour clôturer |
|---|---|---|
| [DEV-INS-1](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-1) · Signature macOS | Le [script de publication](../../scripts-release.ts#L762-L777) vérifie la notarisation. Sur le bundle 0.1.2 publié, `spctl` refuse l’app et `stapler` ne trouve aucun ticket. | Tester une candidate Developer ID avec ticket agrafé, ouverture après téléchargement Safari et conservation des autorisations entre deux versions. |
| [DEV-INS-2](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-2) · Installation en une commande | La lecture de `install.sh` à la racine de `main` répond 404. Le [dépôt de diffusion](https://github.com/makescape/inser-releases/blob/main/README.md) et le [guide](../../RELEASE.md) ne documentent pas cette commande. | Publier l’installeur vérifié. Sur un profil vierge, installer Stable, relancer sans réinstallation et vérifier la provenance et la mise à jour. Tester aussi le refus d’un catalogue invalide. |
| [DEV-INS-3](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-3) · Canal vide | Le [test du 404](../../crates/inser-core/src/app_update/tests.rs#L172-L180) attend `Ok(None)` et `Idle`. La [vérification manuelle](../../crates/inser-core/src/app_update/mod.rs#L1193-L1196) renvoie alors `UpToDate`, qui peut [afficher « À jour »](../../crates/inser-agents/src/app_update.rs#L123-L132). | Distinguer une version déjà installée, un canal sans catalogue, un catalogue sans la cible et une panne réseau. Tester les deux cas vides et vérifier l’écran sur profil jetable. |
| [DEV-INS-4](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-4) · Deux volumes · **Clôturé** | [Le script](../../crates/inser-core/src/app_update/swap.sh#L248-L265) passe par `ditto`. Les tests existants couvrent une [copie interrompue](../../crates/inser-core/src/app_update/tests.rs#L562-L576) et un [refus d’écriture](../../crates/inser-core/src/app_update/tests.rs#L984-L998). | Les trois essais ci-dessous ont réussi. La [procédure de recette](../../RELEASE.md#L291-L361) couvre le dernier critère documentaire. |
| [DEV-INS-5](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-5) · Fraîcheur du catalogue | Les deux [catalogues lus par le client](../../crates/inser-core/src/app_update/mod.rs#L85-L93) répondent HTTP 200 avec `Cache-Control: max-age=300`. Cette consigne de cache ne mesure pas le délai de propagation. Aucun indicateur de propagation trouvé dans la [vue d’état](../../crates/inser-agents/src/app_update.rs#L89-L134). | Chronométrer la recherche manuelle lors d’une publication autorisée. Prouver la disponibilité en moins de 30 secondes ou expliciter l’attente dans l’interface. |
| [DEV-INS-6](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-6) · Icône et version | Le [packaging](../../packaging/Packager.toml#L16) utilise l’ICO et deux PNG de 128 et 64 px. L’archive 0.1.2 s’arrête à 256 px et `CFBundleVersion` vaut `20261207.092218`. | Embarquer les tailles Retina jusqu’à 1024 px et renseigner la version avant signature. Relire le plist, vérifier l’icône dans Finder et contrôler à nouveau la signature. |

### Vérification de l’archive publique

La copie locale de [la version 0.1.2](https://github.com/makescape/inser-releases/releases/tag/v0.1.2) correspond aux catalogues [Stable](https://github.com/makescape/inser-releases/blob/main/inser-catalog.json) et [Dernière](https://github.com/makescape/inser-releases/blob/main/inser-catalog-latest.json) pour `aarch64-apple-darwin`. Les 21 722 688 octets ont pour SHA-256 `fdeaf0d5a1bbca2faaf6ff18dfd49feeb2ddab3ea76b2333be6fdc0272675a8e`. Ces observations concernent cette archive et laissent ouverte la [recette de diffusion de la 0.1.3](2026-12-15-mvp.md#L66-L69).

| Contrôle sur la copie extraite | Observation |
|---|---|
| `codesign --verify --deep --strict`, puis `codesign -dvv` | Intégrité vérifiée. `Signature=adhoc`, `TeamIdentifier=not set`. |
| `spctl --assess --type execute --verbose=2` | `rejected`, code 3. |
| `xcrun stapler validate` | `inser.app does not have a ticket stapled to it.`, code 65. |
| `plutil -extract` et `iconutil -c iconset` | Version courte `0.1.2`, version du bundle horodatée. Trois PNG de 48, 128 et 256 px. |

### DEV-INS-4 · Preuve du remplacement sur deux volumes

Deux builds locales du même arbre ont été compilées dans un dossier jetable. Les identifiants `0.1.3+0000001` (A) et `0.1.4+0000002` (B) sont réservés au test. Chaque bundle a été signé localement avant la copie. Le script [`swap.sh`](../../crates/inser-core/src/app_update/swap.sh) du dépôt a été lancé sans modification. Les données étaient sur le disque du Mac et l’application dans une image HFS+ distincte, montée sans l’ouvrir dans Finder. Aucun réseau sortant pour les deux applications. Le harness était simulé. Le [marqueur d’Inser](../../crates/inser-app/src/main.rs#L85-L93) est écrit après la première image de la vraie fenêtre GPUI.

| Cas mesuré | Signal observé | Contrôles finaux |
|---|---|---|
| A → B, image de 610 Mio | `swap.sh` rend 0. B écrit `0.1.4+0000002`. | Empreintes identiques à B, `codesign --verify --deep --strict` réussi, ancienne version retirée. |
| Numéro de démarrage volontairement discordant, image de 610 Mio | B annonce `0.1.4+0000002`, le script attend `0.1.4+0000003`. Après 8 s, il rend 1. `rejected=yes`. | A redémarre avec son propre marqueur. Intégrité et signature de A vérifiées. |
| Capacité insuffisante, image de 270 Mio | `ditto` produit `No space left on device` et le script rend 1. `rollback.txt` contient `rejected=no` et le motif de copie impossible. | A redémarre intacte, marqueur et signature vérifiés. B est conservée à l’identique sur le volume source. |

Le marqueur du premier lancement de A avait été retiré avant chaque essai. Après chacun des trois essais, aucun reçu `swap.transaction`, verrou `swap.lock` ou répertoire `inser.app.swap.*` ne restait. Les images ont été démontées. Lors du manque de place, le [lecteur du diagnostic](../../crates/inser-core/src/app_update/mod.rs#L628-L650) le retire après lecture. La preuve a été capturée pendant l’exécution, conformément au [test de nouvelle tentative](../../crates/inser-core/src/app_update/tests.rs#L354-L364).

En complément, une copie par `ditto` du vrai bundle 0.1.2 a conservé ses empreintes et sa signature. Avec des exécutables de test signés, un arrêt immédiat de B a aussi déclenché la restauration et la relance de A. La vérification du remplacement n’implique aucune validation Developer ID.

## Missions

Les Kernels 0.6.1 et 0.6.8 annoncent tous deux `harness_mission_state` et `harness_mission_decide` (archive Orcharness `v0.6.1:kernel/host/src/rpc.rs#L676-L681`). Dans les deux profils neufs, `missions` est désactivé. L’inventaire et l’autorisation effective sont donc à vérifier séparément. Ni `harness_plan_assembly`, ni `harness_budget_pool`, ni `harness_budget_set` ne figurent dans ces inventaires. La présence d’un nouveau contrat ne valide pas les écrans d’Inser.

| Ticket | Preuve et écart | Pour clôturer |
|---|---|---|
| [DEV-INS-7](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-7) · Assemblage et budget | Sans inventaire RPC 4, [les anciens réglages sont masqués](../../crates/inser-agents/src/store/mod.rs#L790-L807) et [l’assemblage est filtré](../../crates/inser-agents-ui/src/review/mission_tab.rs#L50-L53). La [notice manuelle](../../crates/inser-agents-ui/src/review/mission_tab.rs#L499-L503) cite encore `plan.auto-advance`. Le [menu](../../crates/inser-agents/src/settings/pages.rs#L410-L412) demande `harness_budget_pool`. La [sauvegarde](../../crates/inser-agents/src/store/settings.rs#L1418-L1427) envoie `shared: true` sans vérifier séparément `harness_budget_set`. | Supprimer le conseil obsolète. Exiger une capacité de lecture pour charger et une capacité d’écriture pour enregistrer. Tester l’inventaire absent, la lecture seule et l’absence d’assemblage. |
| [DEV-INS-8](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-8) · Décisions de mission | Le [client](../../crates/inser-agents/src/harness/client.rs#L363-L368) lit les travailleurs et pilote le plan. La [commande de contrôle](../../crates/inser-agents/src/review/missions.rs#L223-L238) ne couvre pas l’approbation par révision, l’instantané versionné, les décisions par nœud et les alertes durables. [DEV-TOAUTH-33](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-TOAUTH-33) est en cours. | Valider AC-5.2 à AC-5.10 avec le contrat du socle, notamment une réponse perdue puis une reconnexion sans double action ni double alerte. |

[US28](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-52) précise la portée des commandes disponibles et [US33](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-57) décrit l’intégration des contributions. Les deux conservent les dépendances au contrat de mission. Leur création ne valide aucun des anciens critères.

## Portage vers Orcharness

| Ticket | Preuve et écart | Pour clôturer |
|---|---|---|
| [DEV-INS-9](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-9) · Chantier parent | Le Kernel 0.6.1 (archive Orcharness `v0.6.1`) s’installe et démarre sur Mac avec puce Apple. Une archive Windows x64 est publiée, mais le démarrage dans Inser reste à éprouver sur cette plateforme. Les sept sous-tickets 10 à 16 gardent des écarts. | Valider les sept sous-tickets et les parcours de bout en bout sur les cibles annoncées avant de fermer le parent. |
| [DEV-INS-10](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-10) · Isolation des essais · **Recadré** | Le [lanceur](../../e2e/run.ts#L334-L343), son [test](../../e2e/run.test.ts#L221-L227) et le [lancement piloté](../../README.md#L380-L387) séparent volontairement `harness`, `orcharness` et `orcharness-bash`. Les anciens critères 1 et 2 demandaient un chemin commun. La version révisée préserve les trois dossiers. Le lanceur ne vérifie pas le `dataDir` effectivement annoncé avant le premier tour réel. | Vérifier le chemin réel au démarrage et à la relance. Simuler un chemin absent, hors du dossier ou annoncé trop tard. Arrêter le scénario avant le premier envoi dans ces trois cas. |
| [DEV-INS-11](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-11) · Contrats RPC 2 et 4 | La vérification de dérive échoue pour les trois contrats ci-dessous. Le [statut simulé](../../crates/inser-agents/src/harness/mock/machine.rs#L725-L747) n’annonce pas `rpcProtocol` par défaut. | Distinguer les commandes locales des RPC, borner la compatibilité des travailleurs aux versions qui les proposent et prouver le basculement du mock de RPC 4 à RPC 2. |
| [DEV-INS-12](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-12) · Installation d’un paquet local | Le [contrôle du manifeste](../../crates/inser-core/src/harness/package.rs#L467-L478) et le démarrage du vrai Kernel passent. [L’installateur tiers](../../crates/inser-core/src/harness/package.rs#L954-L1000) écrit le pointeur du paquet. Le [contrôle du protocole annoncé](../../crates/inser-core/src/harness/daemon.rs#L215-L236) intervient au démarrage. | Le critère 2 impose `--rpc-protocol` (archive Orcharness `v0.6.1:kernel/host/src/bin/orcharness-kerneld.rs#L8-L25`) avec délai **avant** activation. Vérifier qu’un paquet contradictoire ne remplace jamais le précédent, puis le repli RPC 2 hors ligne et le traitement du canal tiers. |
| [DEV-INS-13](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-13) · Sessions et comptes · **Recadré** | Le [profil Kernel](../../crates/inser-core/src/harness/mod.rs#L155-L182) est propre à Inser, avec priorité au chemin explicite. Les [données historiques](../../README.md#L211-L219) restent séparées. Pas de preuve de reprise des comptes, sessions, réglages et droits demandés. | Prouver la reprise consentie sur copie compatible en conservant la source intacte. Vérifier ancien seul, coexistence, verrou occupé, interruption et repli. [US34](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-58) porte sur un historique CLI et ne couvre pas ce transfert. |
| [DEV-INS-14](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-14) · Processus et réglages | Le [préfixe de publication](../../crates/inser-agents/src/review/copy.rs#L99-L103) dépend du protocole. Le [classement des enfants directs](../../crates/inser-core/src/usage.rs#L43-L54) range `orcharness-bash` dans « Autre ». Le [libellé des drapeaux](../../crates/inser-agents/src/settings/flags.rs#L19-L24) indique toujours `TERMORCHARNESS_FLAGS`. | Tester le classement de Bash et de ses descendants, les deux noms de variable, la compatibilité des déclarations MCP et les anciens journaux. |
| [DEV-INS-15](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-15) · Distribution de Kernel et Bash · **Recadré** | Sur un profil vierge Mac Apple Silicon, les deux canaux utilisent la [même version épinglée](../../crates/inser-core/src/harness/package.rs#L127-L141). Les [profils historiques](../../crates/inser-core/src/harness/package.rs#L536-L546) gardent leur catalogue. Le [guide](../../README.md#L174-L195) confirme ce choix. | Valider les sept critères du ticket. Trancher la cadence de mise à jour, préserver le choix manuel, tester les deux exécutables du même paquet sur Mac et le Kernel sur Windows. Vérifier la reprise après interruption et le retour arrière automatique. |
| [DEV-INS-16](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-16) · Textes et documentation | Les consignes [M05](../../e2e/2-moyen/M05-recherche-web-ask-sans-approbation.yaml#L22) et [D01](../../e2e/3-difficile/D01-bypass-pendant-approbation-reel.yaml#L26) demandent encore `termorcharness.web_search` et `termorcharness.write_file`. Le [réglage visible](../../crates/inser-agents-settings/src/pages/flags.rs#L603-L606) conserve l’ancien nom. | Adapter les consignes et les libellés, recenser les alias nécessaires, puis rejouer les deux scénarios réels et vérifier les écrans sur les deux générations. |

### Pourquoi le contrôle du contrat reste rouge

Les tests usuels peuvent terminer sans comparer les contrats si le fichier généré est absent. Chaque version examinée de `packages/harness-client/src/contract.ts` a été placée dans un répertoire isolé, puis la variable [`ORCHARNESS_DIR`](../../crates/inser-agents/src/harness/drift_tests.rs#L169-L183) a été renseignée pour forcer la comparaison.

| Contrat utilisé | Résultat sur quatre tests | Écarts signalés |
|---|---|---|
| v0.4.0 demandée dans DEV-INS-11 (archive Orcharness `v0.4.0:packages/harness-client/src/contract.ts`) | Deux échecs | [`WorkerSessions` absent](../../crates/inser-agents/src/harness/drift_tests.rs#L201-L207), `harness_workers` et les deux noms locaux ci-dessous. |
| v0.6.1 épinglée dans Inser (archive Orcharness `v0.6.1:packages/harness-client/src/contract.ts`) | Un échec | [La comparaison des méthodes](../../crates/inser-agents/src/harness/drift_tests.rs#L223-L255) signale `harness_machine_engines` et `harness_machine_models`. |
| Révision 9a6a084 du paquet 0.6.8 (archive Orcharness `9a6a084:packages/harness-client/src/contract.ts`) | Un échec | Les mêmes deux noms locaux sont signalés. |

Le [routage d’Inser](../../crates/inser-core/src/harness/mod.rs#L972-L982) traduit ces deux commandes en `harness_engines` et `harness_models`. Le test doit comparer les noms transmis au daemon. L’échec sur 0.6.1 et 0.6.8 ne démontre donc pas une panne du Kernel.

```sh
# Exécuter depuis inser-native avec une racine distincte pour chaque contrat.
ORCHARNESS_DIR="$racine_contrat" cargo test --offline --locked -p inser-agents --lib harness::drift_tests -- --nocapture
```

## Contrôles supplémentaires des tickets conservés ouverts

Une deuxième passe ciblée a donné **740 réussites et cinq tests ignorés**. Les 30 tests du lanceur et les 69 tests de publication ont réussi. Les filtres Rust ont validé 145 tests dans `inser-core`, 396 dans `inser-agents`, 12 dans `inser-agents-ui` et 88 dans `inser-agents-settings`. Aucun test de `inser-agents-shell` ne correspond à ces filtres. Les deux passes se recouvrent, leurs totaux ne s’additionnent pas.

Six essais supplémentaires ont été écrits dans une **copie temporaire** des sources pour vérifier les critères manquants. Les six assertions correspondant au comportement demandé ont échoué. Ces essais de diagnostic ne figurent pas dans la suite du dépôt.

| Ticket | Montage et constat | Conséquence |
|---|---|---|
| DEV-INS-3 | Un 404, un catalogue signé limité à Windows et une version déjà installée renvoient tous `UpToDate`. Le champ `latest` est vide dans les deux premiers cas. Une mise à jour valide renvoie `Ready`. | La recherche manuelle ne distingue pas les deux canaux vides de la version déjà installée. |
| DEV-INS-7 | Sans inventaire, l’assemblage est masqué en RPC 4 et proposé en RPC 2. Le [test historique](../../crates/inser-agents-ui/src/review/mission_tab.rs#L846-L858) prévoit cette différence. | Fixer la règle de compatibilité RPC 2 et vérifier le refus quand aucune capacité n’est prouvée. |
| DEV-INS-7 | Avec `harness_budget_pool` seul et l’option active, la sauvegarde a envoyé une écriture malgré l’absence de `harness_budget_set`. | Vérifier le droit d’écriture au moment de la sauvegarde. |
| DEV-INS-11 | La connexion au double par défaut renvoie `rpc_protocol = None` au lieu de `Some(4)`. | Le profil de test RPC 4 demandé ne s’active pas par défaut. |
| DEV-INS-12 | Dans un répertoire jetable, installer un second paquet tiers dont le manifeste annonce 4 et dont `--rpc-protocol` renvoie 2 fait passer `tiers.txt` de `0.6.1+aaaaaaa` à `0.6.2+bbbbbbb`. | Le choix change avant la validation de l’exécutable. Cet essai ne mesure pas ce que ferait le daemon ensuite. |
| DEV-INS-14 | Arbre simulé avec Inser, Kernel et Bash comme enfants directs, un enfant de Bash et un processus indépendant. Le Kernel est classé `Harness`. Bash, son enfant et le processus indépendant sont classés `Other`. | Corriger l’attribution de Bash et de ses descendants en conservant le classement du processus indépendant. |

Pour DEV-INS-5, la durée de cache annoncée sur les deux canaux est de cinq minutes. Le [minuteur de l’application](../../crates/inser-core/src/app_update/mod.rs#L85) et [celui du harness](../../crates/inser-core/src/harness/mod.rs#L117) fixent tous deux une attente de quinze minutes. Le guide indique une heure pour le [harness](../../README.md#L184) et pour [Inser](../../README.md#L247). Aucun de ces délais ne prouve la visibilité d’une nouvelle version en moins de trente secondes lors d’une recherche manuelle.

<a id="recette-paquets-mac"></a>

## Recette des deux paquets sur Mac

La [stratégie des 48 US](../features/parite-agents/plan.md#decision-harness) distingue une intégration dans Inser, un changement du contrat hôte et une mise à jour du paquet. Les essais suivants portent sur deux copies Mac arm64. La première provient de la version publique 0.6.1 (archive Orcharness `v0.6.1`) épinglée. La seconde vient d’un paquet sélectionné manuellement, issu de la révision 9a6a084 (archive Orcharness `9a6a084c4762`). Les empreintes des sept fichiers de chaque manifeste ont été vérifiées.

| Épreuve | Paquet 0.6.1 | Paquet 0.6.8 |
|---|---|---|
| Versions au démarrage | Kernel `0.6.1+7ce6881` et Bash `0.2.0` | Kernel `0.6.8+9a6a084` et Bash `0.5.2` |
| Contrat sur un profil neuf | RPC 4 sur les deux. 113 entrées dans `server_methods` du Kernel. | RPC 4 sur les deux. 115 entrées. Le Kernel ajoute `harness_mcp_gateway` et `harness_engine_account_home`. |
| Démarrage et décodage du vrai Kernel | Les deux tests du dépôt passent. | Les deux mêmes tests passent. |
| Sélection de Bash, retour au Kernel, puis retour à Bash | Profils distincts, versions attendues, aucun repli, `tiers.txt` inchangé. | Même résultat. Le protocole MCP de Bash et la passerelle du Kernel sont tous deux annoncés. |
| Création sur un profil neuf du Kernel avec moteur déterministe | Cinq scénarios réussis, cinq sessions et six tours retrouvés au redémarrage. | Les cinq mêmes scénarios réussissent, avec le même nombre de sessions et de tours. |

**Tests du dépôt.** Exécuter [le test du daemon](../../crates/inser-core/src/harness/mod.rs#L1890-L1946) et [le test du client](../../crates/inser-agents/src/harness/core.rs#L215-L270) une fois par paquet. Depuis la racine d’Inser, affecter à `paquet_verifie` le chemin absolu de la copie contrôlée. La commande crée un nouveau profil par test, sans modifier l’environnement du terminal à la sortie. Vérifier qu’un test a réussi pour chaque commande. Les dossiers affichés peuvent ensuite être retirés après examen.

```sh
(
  set -eu
  : "${paquet_verifie:?Indiquer le chemin absolu de la copie du paquet}"
  case "$paquet_verifie" in
    /*) test -f "$paquet_verifie/harness.json" ;;
    *) echo "Chemin absolu requis" >&2; exit 1 ;;
  esac
  unset INSER_HARNESS
  export INSER_HARNESS_PACKAGE="$paquet_verifie"
  for crate in inser-core inser-agents; do
    profil=$(mktemp -d "${TMPDIR:-/tmp}/inser-recette.XXXXXXXX")
    printf 'Profil jetable %s\n' "$profil"
    export INSER_DATA_DIR="$profil/inser" INSER_HARNESS_TEST_DATA="$profil/test"
    export ORCHARNESS_KERNEL_DATA="$profil/kernel" ORCHARNESS_BASH_DATA="$profil/bash"
    export TERMORCHARNESS_DATA="$profil/ancien" CODEX_HOME="$profil/codex" CLAUDE_CONFIG_DIR="$profil/claude"
    mkdir "$INSER_DATA_DIR" "$INSER_HARNESS_TEST_DATA" "$ORCHARNESS_KERNEL_DATA" "$ORCHARNESS_BASH_DATA"
    case "$crate" in
      inser-core) nom=the_packaged_daemon_answers_and_streams_over_stdio ;;
      inser-agents) nom=orcharness_rpc_4_reponses_du_client_reel ;;
    esac
    cargo test --locked --offline -p "$crate" --lib "$nom" -- --ignored
  done
)
```

**Essais complémentaires sur copie.** Un essai temporaire a utilisé les deux vrais exécutables avec le transport d’Inser et un catalogue simulé. Il a vérifié le routage des réglages vers le Kernel et des demandes de session vers Bash, sans appel fournisseur. Une première version de cet essai lisait chaque entrée brute de `server_methods` comme une chaîne. La lecture du champ `name`, conforme au [décodeur d’Inser](../../crates/inser-core/src/harness/mod.rs#L1228-L1247), a permis de vérifier les deux versions.

**Passage à la version suivante et restauration.** Une copie de [`check_kernel`](../../crates/inser-agents/examples/check_kernel/main.rs#L91-L129) a été adaptée pour sélectionner chaque paquet et relire les identifiants des cinq sessions. Après arrêt de 0.6.1, une sauvegarde du répertoire d’essai a été vérifiée par empreinte. Les cinq identifiants et les six entrées `turn.started` ont été retrouvés après démarrage et relance sous 0.6.8. Les données de cet essai ont ensuite été mises de côté. La sauvegarde antérieure, restaurée à son emplacement initial, a rendu les cinq identifiants et six tours sous 0.6.1. La sauvegarde elle-même est restée identique.

**Limites.** La recette prouve la relecture des sessions de test du Kernel et le retour sur une sauvegarde. Elle laisse ouverts la sélection automatique d’une mise à jour et son repli automatique, la reprise de conversations Bash existantes, le fonctionnement complet d’une intégration MCP, la migration depuis RPC 2 et les essais Linux et Windows. La révision manuelle ne constitue pas une nouvelle version publique épinglée.

## Périmètre et première passe de vérification

Lecture des tickets, sous-tickets et commentaires du projet Inser dans OpenTrack, puis inspection du code et des tests de l’arbre de travail `feat/templates-ui` à partir de `e3b841b`, modifications locales incluses. La branche distante `main` pointait sur `e065e9f`. Une réussite locale ne valide ni une livraison sur `main`, ni une diffusion publique. La recette concerne macOS sur puce Apple.

| Commande ou périmètre | Résultat observé |
|---|---|
| `bun test ./scripts-release.test.ts ./e2e/run.test.ts` | 99 réussites. |
| `inser-core`, filtres `app_update:: catalog:: harness:: usage::` | 145 réussites et quatre tests ignorés au premier passage. |
| `inser-agents`, filtres `harness:: compose:: thread:: settings:: review:: store::tests::missions store::tests::settings store::tests::turns` | 570 réussites et un test ignoré au premier passage. Comparaison avec chaque contrat externe détaillée plus haut. |
| `inser-agents-ui` et `inser-agents-settings`, filtres `mission_tab:: agents_tab:: harness_update:: app_update:: pages::` | 12 et 88 réussites. |
| Bibliothèque `inser-agents-shell` complète | 216 réussites. |
| Trois tests ignorés rejoués séparément | Installation sur Stable et Dernière, échanges du daemon sur les flux standard, réponses du client RPC 4. Trois réussites avec le paquet officiel. |
| `make check-kernel` | `Ordinary`, `Allow`, `Deny`, `Changed` et `Stop` réussissent avec le Kernel `0.6.1+7ce6881` et un moteur local déterministe. Cinq sessions et six tours persistent après redémarrage. |

Les filtres Rust s’exécutent sous `INSER_HARNESS=mock cargo test --locked --offline -p <crate> --lib -- <filtres>`. Les 1 031 réussites de la première passe sont comptées avant les trois reprises et les deux vérifications de dérive avec contrat. Les tests spéciaux `a_prepared_release_is_read_extracted_and_verified` (ancien catalogue préparé) et `releve_d_un_processus` (observation d’un processus) restent hors de cette passe.

Les quatre changements dans OpenTrack portent sur les seuls tickets 4, 10, 13 et 15. Il n’y a eu ni publication, ni utilisation d’un compte fournisseur, ni migration d’un profil utilisateur. Les lancements Windows, la conservation des permissions après mise à jour, les scénarios réels M05/D01 et la mesure du délai après publication restent à vérifier.
