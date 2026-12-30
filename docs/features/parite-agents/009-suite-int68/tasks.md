# Tâches · Passer au vert sur Mac et solder la dette

[Plan](plan.md) · [Contrats amont proposés](contracts/amont-orcharness.md) · [Recette](quickstart.md) · [Ordre des lots](../plan.md)

Une case cochée vaut pour la tâche, avec le commit ou la preuve en fin de ligne ; elle ne clôt pas l’US, dont les trois AC restent à prouver au niveau demandé. Les chemins sont relatifs à la racine du dépôt. Chaque US commence par un test en échec et se termine par ses trois AC, son SC et la preuve de clôture nommée dans la [spécification](spec.md). Une tâche marquée **[amont]** attend un Kernel candidat. Une tâche marquée **[propriétaire]** attend une ressource ou une autorisation.

## Phase 1 · Préparer la recette

Avant la première tâche, transmettre au propriétaire la liste des ressources de la [vague 2](plan.md#ordre-conseillé) et l’US que chacune débloque : certificat, comptes d’essai, second Mac, Xcode, SDK Android, autorisation des notifications. Préparer des profils jetables et des dépôts d’essai sans donnée personnelle.

<a id="us50"></a>

## Phase 2 · [US50 · Rendre la suite de tests stable sous charge](spec.md#us50) · P0 · a

Socle de toutes les clôtures.

- [x] T261 [US50] Reproduire le SIGKILL au démarrage sous charge sur les cinq tests visés dans `crates/inser-core/src/backend/local_process/project_actions/tests.rs`. Consigner la fréquence. *Fait le 18/12/2026 : 6aaf76b.*
- [x] T262 [US50] Factoriser la garde `KILLED_AT_START_ATTEMPTS` en une aide commune et l’appliquer aux cinq tests, sans masquer un autre écart. *Fait le 18/12/2026 : 6aaf76b.*
- [x] T263 [US50] Isoler la cause de l’échec intermittent de `review::publication::journal` dans `crates/inser-agents/src/review/publication/journal.rs` (état partagé, ordre) et la corriger. *Fait le 18/12/2026 : 6aaf76b.*
- [x] T264 [US50] Mesurer `cargo clippy --workspace --all-targets` sur le commit courant, corriger ou justifier chaque avertissement. *Fait le 18/12/2026 : 791882f, 1328d9b.*

**Sortie** — [Recette SC-050](quickstart.md#us50).

<a id="us49"></a>

## Phase 3 · [US49 · Installer une version signée et notarisée](spec.md#us49) · P0 · c

- [ ] T257 [US49] Relire `RELEASE.md`, `scripts-release.ts` et `packaging/install.sh` contre la [recette Developer ID](../../../recette-developer-id.md). Signaler tout écart avant la recette réelle.
- [ ] T258 [US49] Ajouter un test sur double pour une archive à empreinte fausse et une signature absente dans `packaging/install.test.ts`, inser précédent intact.
- [ ] T259 [US49] **[propriétaire]** Produire deux builds signées et notarisées sur le Mac de publication. Remplir les étapes 1 à 3 de la grille.
- [ ] T260 [US49] **[propriétaire]** Installer sur le second Mac, ouvrir après téléchargement Safari, mettre à jour vers la seconde build. Remplir les étapes 4 et 5.

**Sortie** — [Recette SC-049](quickstart.md#us49).

<a id="us51"></a>

## Phase 4 · [US51 · Confirmer un relais jusqu’au nouveau fil](spec.md#us51) · P1 · a

- [x] T265 [US51] Tester une admission perdue après confirmation et l’absence de second relais dans `crates/inser-agents/src/store/relay/preview.rs`. *Fait le 18/12/2026, prouvé par tests et sur Kernel 0.6.1 et 0.6.8.*
- [x] T266 [US51] Afficher la provenance dans le fil de destination et relier la confirmation à l’admission effective dans `crates/inser-agents-ui/src/thread/model_picker/relay_preview.rs`. *Fait le 18/12/2026.*
- [x] T267 [US51] Jouer la confirmation à l’écran en FR et EN sur harness simulé. Option **[propriétaire]** : relais réel entre deux comptes d’essai. *Fait le 18/12/2026 sur Kernel réel, moteurs locaux synthétiques ; l’option propriétaire reste ouverte.*

**Sortie** — [Recette SC-051](quickstart.md#us51).

<a id="us52"></a>

## Phase 5 · [US52 · Remarques au clavier et fichier renommé](spec.md#us52) · P1 · a + b

- [x] T268 [US52] Tester le focus, les déplacements et le retour à la ligne annotée. *26/12/2026, tests GPUI de `thread/composer/card_tests.rs` et recette FS-07.*
- [x] T269 [US52] Rendre chaque carte et ses actions identifiables au clavier. *26/12/2026, trois remarques sur le même fichier, parcours Tab et Maj+Tab, DEV-INS-88.*
- [x] T270 [US52] Lire `oldPath` dans le contrat et afficher « ancien chemin inconnu » quand il manque ou qu’il est illisible. *26/12/2026, contrôles FR et EN des cartes, du diff et de la confirmation, DEV-INS-88 et 230.*
- [x] T271 [US52] **[amont]** Rejouer AC-52.2 avec l’ancien chemin attesté. *26/12/2026, scénario D57 avec le Kernel de développement, D58 en Non commité sous Bash. Journal, positions, envoi unique et captures dans FS-07.*

**Sortie** — [Recette SC-052](quickstart.md#us52).

<a id="us53"></a>

## Phase 6 · [US53 · Actions de projet sur de vrais processus](spec.md#us53) · P1 · a

- [x] T272 [US53] Tester la fermeture entre la réponse de démarrage et le déclencheur de création, puis la proposition au retour, dans `crates/inser-agents/src/review/terminals/project_actions/created_tests.rs`. *Fait le 18/12/2026, prouvé par tests.*
- [x] T273 [US53] Signaler au retour une préparation qui n’est pas partie, sans exécution automatique, dans `crates/inser-agents/src/review/terminals/project_actions.rs`. *Fait le 18/12/2026 : déduit du journal des exécutions, sans intention durable ; prouvé réel FR et EN.*
- [x] T274 [US53] Empêcher le terminal de capter Tab quand le panneau a le focus et documenter le raccourci de retour dans `crates/inser-agents-ui/src/review/task_terminal/project_actions_panel.rs` et `docs/actions-projet.md`. *Fait le 18/12/2026 : ede3478, prouvé réel FR et EN.*
- [ ] T275 [US53] Jouer la recette GPUI FR et EN sur Kernel réel avec deux worktrees et un serveur témoin local. *Départ automatique joué le 18/12/2026 (30 créations, 30 départs) ; reste AC-53.1, deux serveurs et l’arrêt d’un seul.*

**Sortie** — [Recette SC-053](quickstart.md#us53).

<a id="us54"></a>

## Phase 7 · [US54 · Libérer une copie revérifiée par l’hôte](spec.md#us54) · P1 · b

- [x] T276 [US54] Tester l’annonce du jeton, son absence et une réponse perdue dans `crates/inser-agents/src/review/release_tests.rs`. *Fait le 18/12/2026 : bc1e4db, prouvé par tests.*
- [x] T277 [US54] Négocier l’annonce, transmettre `previewToken` et relire le reçu. *26/12/2026, DEV-INS-90 et 229, contrôles du menu, du dossier et de la reprise dans WT-03.*
- [x] T278 [US54] **[amont]** Rejouer les trois cas sur un Kernel qui sert AMONT-4. *26/12/2026, copie propre, fichier ajouté après l’aperçu et dossier direct dans WT-03. Les deux anciens paquets d’AC-54.3 restent à jouer.*

**Sortie** — [Recette SC-054](quickstart.md#us54).

<a id="us55"></a>

## Phase 8 · [US55 · Vrais tickets et vrais avis système](spec.md#us55) · P1 · c

- [ ] T279 [US55] Vérifier que les journaux de lecture GitHub et Linear ne contiennent ni jeton ni extrait privé, test dans `crates/inser-core/src/backend/tickets/tests.rs`.
- [x] T280 [US55] Afficher l’état « Avis refusés par le système » et borner les tentatives après un refus. *26/12/2026, tests locaux d’admission et de remise dans DEV-INS-91 et AU-02. T282 reste ouvert pour le contrôle système.*
- [ ] T281 [US55] **[propriétaire]** Jouer AC-55.1 sur le compte GitHub et l’espace Linear d’essai. Relire le ticket distant avant et après.
- [ ] T282 [US55] **[propriétaire]** Jouer AC-55.2 et AC-55.3 sur le Mac de recette, notifications autorisées puis refusées.

**Sortie** — [Recette SC-055](quickstart.md#us55).

<a id="us56"></a>

## Phase 9 · [US56 · Publier une vraie PR en brouillon](spec.md#us56) · P1 · c (+ b)

- [ ] T283 [US56] Rejouer sur double la coupure entre push et création de PR, et vérifier qu’aucun second commit ne part, dans `crates/inser-agents/src/review/actions/tests.rs`.
- [ ] T284 [US56] **[propriétaire]** Activer `changes.publish` sur un profil jetable et publier sur le dépôt d’essai. Relire la PR par `gh pr view`.
- [ ] T285 [US56] **[propriétaire]** Jouer « Préparer une correction » en public EN et privé FR pour compléter la matrice US14.
- [ ] T286 [US56] Garder « avancer la branche » et « passer en prête » indisponibles avec leur raison, test de non-régression. Ouvrir AMONT-9 si le propriétaire le souhaite.

**Sortie** — [Recette SC-056](quickstart.md#us56).

<a id="us57"></a>

## Phase 10 · [US57 · Vrai simulateur et vrai émulateur](spec.md#us57) · P1 · c + a

- [ ] T287 [US57] Tester un saut d’horloge pendant une libération dans `crates/inser-core/src/backend/devices/tests.rs`. Rouge sur le marqueur actuel.
- [ ] T288 [US57] Rendre l’échéance de `releasing_until` insensible à l’heure murale dans `crates/inser-core/src/backend/devices/ledger.rs`. Relire les anciens registres.
- [ ] T289 [US57] Décrire réservation, libération et marqueur dans `docs/appareils-virtuels.md`.
- [ ] T290 [US57] **[propriétaire]** Jouer AC-57.1 et AC-57.2 avec Xcode et le SDK Android sur le Mac de recette. Corriger les formats de sortie de `simctl` et `adb` constatés.

**Sortie** — [Recette SC-057](quickstart.md#us57).

<a id="us58"></a>

## Phase 11 · [US58 · Annuler et rétablir sur le vrai Kernel](spec.md#us58) · P1 · b

- [ ] T291 [US58] Tester la négociation du protocole, le sommet attendu et le refus sur sommet changé dans `crates/inser-agents/src/store/tests/pilotage.rs`.
- [ ] T292 [US58] Transmettre le tour attendu et lire l’effet déclaré sur les fichiers dans `crates/inser-agents/src/store/history.rs`. Paquets 0.6.1 et 0.6.8 inchangés.
- [ ] T293 [US58] **[amont]** Rejouer l’aller-retour sur un Kernel candidat qui sert AMONT-2.

**Sortie** — [Recette SC-058](quickstart.md#us58).

<a id="us59"></a>

## Phase 12 · [US59 · Reprendre nativement une conversation importée](spec.md#us59) · P1 · b + c

- [ ] T294 [US59] Lire la déclaration de reprise de l’hôte et alimenter `HostResumeContract` dans `crates/inser-agents/src/persist/imports/resume.rs`. Test sur double.
- [ ] T295 [US59] Proposer « Reprendre dans le moteur » seulement si déclarée, avec relecture après réponse perdue, dans `crates/inser-agents-shell/src/quick_start/imports.rs`.
- [ ] T296 [US59] **[amont]** **[propriétaire]** Rejouer sur Kernel candidat avec des comptes Codex et Claude d’essai. Empreintes des sources avant et après.

**Sortie** — [Recette SC-059](quickstart.md#us59).

<a id="us60"></a>

## Phase 13 · [US60 · Session multi-dépôt attribuée par racine](spec.md#us60) · P1 · b + a

- [x] T297 [US60] Fournir les dossiers du profil temporaire par la construction `automation` sans sélecteur natif. *26/12/2026, D34 sous Kernel puis Bash et refus des chemins étrangers, DEV-INS-96. Le départ unique reste soumis à l’attribution par racine.*
- [ ] T298 [US60] Remplacer `review_names_roots` par la lecture de l’annonce d’attribution dans `crates/inser-agents/src/harness/contract.rs`. Paquets actuels toujours refusés.
- [ ] T299 [US60] Brancher l’identité de racine rendue par l’hôte dans `crates/inser-agents/src/new_session/roots/review.rs` à la place du double.
- [ ] T300 [US60] **[amont]** Rejouer SC-060 sur un Kernel candidat qui sert AMONT-1.

**Sortie** — [Recette SC-060](quickstart.md#us60).

<a id="us64"></a>

## Phase 14 · [US64 · Mise à jour propre sur un vrai paquet](spec.md#us64) · P1 · a + c

- [ ] T311 [US64] Tester un témoin `.child.<pid>` orphelin et un témoin d’un processus vivant dans `crates/inser-core/src/app_update/tests.rs`. Rouge sur le code actuel.
- [ ] T312 [US64] Retirer les témoins orphelins dans `cleanup()`, sans toucher à un témoin vivant.
- [ ] T313 [US64] **[propriétaire]** Publier deux versions signées sur un canal de test isolé et mettre à jour depuis l’app.
- [ ] T314 [US64] **[propriétaire]** Provoquer un remplacement en échec et vérifier le retour arrière signalé une fois.

**Sortie** — [Recette SC-064](quickstart.md#us64).

<a id="us61"></a>

## Phase 15 · [US61 · Programmer sur l’hôte réel](spec.md#us61) · P2 · b

- [ ] T301 [US61] Décrire dans `UpstreamHost` la négociation de l’admission idempotente et de la relecture d’une clé, test sur double dans `crates/inser-core/src/harness/schedule/tests.rs`.
- [ ] T302 [US61] Brancher l’admission réelle dans `crates/inser-core/src/harness/schedule.rs`. Refus inchangé sans annonce.
- [ ] T303 [US61] **[amont]** Rejouer trois créneaux et une coupure sur un Kernel candidat qui sert AMONT-5.

**Sortie** — [Recette SC-061](quickstart.md#us61).

<a id="us62"></a>

## Phase 16 · [US62 · Rattacher un hôte distant réel](spec.md#us62) · P2 · à trancher + c

- [ ] T304 [US62] **[propriétaire]** Trancher l’option A ou B de l’[étude](research.md#transport-distant).
- [ ] T305 [US62] Option A : servir `inser.attach/1` sur un transport authentifié depuis le service, à côté de `crates/inser-core/src/harness/attachment/mod.rs`. Option B : rédiger AMONT-6 et attendre le Kernel candidat.
- [ ] T306 [US62] Remplacer `Unavailable` par le transport retenu, en choisissant `Lost` dès que la requête a pu partir.
- [ ] T307 [US62] **[propriétaire]** Rejouer SC-062 sur deux Mac réels, client de bureau et client Web.

**Sortie** — [Recette SC-062](quickstart.md#us62).

<a id="us63"></a>

## Phase 17 · [US63 · Missions : canal client et contrat parent](spec.md#us63) · P2 · b

- [ ] T308 [US63] Annoncer `CLIENT_MISSION_FEATURES` à la connexion quand l’hôte sait les recevoir, test sur double dans `crates/inser-agents/src/review/missions/operator.rs`.
- [ ] T309 [US63] Masquer budget partagé et assemblage avec leur raison tant que leurs méthodes ne sont pas annoncées, dans `crates/inser-agents-ui/src/review/mission_tab.rs`.
- [ ] T310 [US63] **[amont]** Rejouer l’approbation unique sur un Kernel candidat qui sert AMONT-8, option `missions` activée par le propriétaire sur un profil jetable.

**Sortie** — [Recette SC-063](quickstart.md#us63).

<a id="us65"></a>

## Phase 18 · [US65 · Génération du propriétaire publiée](spec.md#us65) · P2 · a

- [ ] T315 [US65] Reproduire le lecteur qui continue après une reprise de propriété par un test rouge dans `crates/inser-core/src/harness/service/tests.rs`.
- [ ] T316 [US65] Publier la génération à chaque client et imposer reconnexion et relecture au changement, dans `crates/inser-core/src/harness/service.rs` et `crates/inser-core/src/harness/service/client.rs`.
- [ ] T317 [US65] Afficher « service relancé, à relire » dans la vue concernée, FR et EN.

**Sortie** — [Recette SC-065](quickstart.md#us65).

<a id="us66"></a>

## Phase 19 · [US66 · Squash : tête changée et titre long](spec.md#us66) · P2 · a

- [x] T318 [US66] Tester un push pendant que le récapitulatif est ouvert dans `crates/inser-agents/src/review/panel/squash/tests.rs`.
- [x] T319 [US66] Relire la tête au retour du focus et sur demande, 30 s au moins entre deux, périmer le récapitulatif, dans `crates/inser-agents/src/review/panel/squash.rs`.
- [ ] T320 [US66] Afficher le titre entier avec un nom accessible complet, petite fenêtre comprise.

**Sortie** — [Recette SC-066](quickstart.md#us66).

<a id="us67"></a>

## Phase 20 · [US67 · Inventorier les noms historiques](spec.md#us67) · P2 · a

- [ ] T321 [US67] Fixer la méthode de décompte et classer les occurrences de `termorcharness` dans un inventaire versionné.
- [ ] T322 [US67] Ajouter un contrôle qui échoue sur une occurrence hors catégorie, branché à `make check-mvp`.
- [ ] T323 [US67] Relire Réglages › Développement en FR et EN.

**Sortie** — [Recette SC-067](quickstart.md#us67).

<a id="us68"></a>

## Phase 21 · [US68 · Voir une publication réelle et un canal réellement vide](spec.md#us68) · P1 · a + c

- [ ] T326 [US68] Ajouter dans `crates/inser-core/src/app_update/tests.rs` un test en échec qui fixe le message affiché quand l’origine répond 403 avec `x-ratelimit-remaining: 0` puis que le CDN sert un catalogue sans entrée pour la cible : « non confirmé », jamais « canal vide » ni « À jour ».
- [ ] T327 [US68] **[propriétaire]** Trancher le canal de la recette : publication réelle sur `makescape/inser-releases` ou canal de test isolé lisible par inser, décision commune avec US64.
- [ ] T328 [US68] Ajouter à `bun scripts-release.ts verify` l’horodatage de la première lecture où l’origine sert le nouveau catalogue, pour chronométrer la recette sans estimation.
- [ ] T329 [US68] **[propriétaire]** Publier ou promouvoir trois fois, chronométrer la recherche manuelle d’un inser publié sur profil jetable, rejouer le canal vide réel et le plafond atteint, en FR et EN.

**Sortie** — [Recette SC-068](quickstart.md#us68).

<a id="us69"></a>

## Phase 22 · [US69 · Refus de profil sur vrai daemon](spec.md#us69) · P1 · a

- [ ] T330 [US69] Ajouter à `e2e/run.ts` une injection réservée à la recette (profil d’une autre famille, lien sortant, suspension du daemon) et un test dans `e2e/run.test.ts` qui échoue tant que le rapport ne compte pas les `run_flow` par cas.
- [ ] T331 [US69] Écrire le rapport par famille au format de preuve de clôture (cas, attendu, reçu, envois, empreintes) à côté des résultats du scénario.
- [ ] T332 [US69] Jouer les cinq refus sur Kernel 0.6.1 et sur RPC 2 0.2.23, puis la bascule Kernel vers Bash sur 0.6.8 avec relance, dans des racines jetables.
- [ ] T333 [US69] Aligner `e2e/README.md` sur la recette jouée et joindre les résultats à DEV-INS-10.

**Sortie** — [Recette SC-069](quickstart.md#us69).

<a id="us70"></a>

## Phase 23 · [US70 · Compatibilité historique RPC 2 prouvée ou retirée](spec.md#us70) · P2 · a

- [ ] T334 [US70] Rejouer `drift_tests` avec `ORCHARNESS_DIR` sur `v0.4.0`, consigner chaque écart et isoler le changement d’int52 qui le provoque.
- [ ] T335 [US70] **[propriétaire]** Trancher entre réparer la comparaison à `v0.4.0` et retirer ce critère de DEV-INS-11 avec justification écrite.
- [ ] T336 [US70] Ajouter dans `crates/inser-core/src/harness/mod.rs` un test en échec : paquet tiers retiré, catalogue historique injoignable, le 0.2.x de `current.txt` démarre et reste dans `fallback.txt`.
- [ ] T337 [US70] Jouer le démarrage réel du 0.2.x en ligne et hors ligne, puis capturer les trois écrans avec l’inser précédent et avec `main` en FR et EN.

**Sortie** — [Recette SC-070](quickstart.md#us70).

<a id="us71"></a>

## Phase 24 · [US71 · Passer réellement à une deuxième épingle du Kernel](spec.md#us71) · P1 · a + c

- [ ] T338 [US71] Ajouter dans `crates/inser-core/src/harness/mod.rs` un test en échec : profil vierge, épingle présente, réseau coupé, la fenêtre reçoit « Aucun harness installé » (`missing` de `daemon()`, `Missing::of` dans `crates/inser-agents/src/harness/update.rs`) et non l’échec curl, puis le corriger.
- [ ] T339 [US71] **[propriétaire]** Publier une release orcharness après 0.6.1 avec `SHA256SUMS` et choisir la version à épingler, ainsi que le sort de l’entrée Windows.
- [ ] T340 [US71] **[propriétaire]** Changer l’épingle Mac selon les étapes 1 à 4 de `RELEASE.md` : `pinned_kernel_for`, `KERNEL_BUILD`, `KERNEL_RELEASE_URL` et `each_covered_target_has_one_official_pin_shared_by_both_channels`, après essai par `INSER_HARNESS_PACKAGE`.
- [ ] T341 [US71] Jouer le passage sur deux profils jetables avec sessions Kernel et Bash, la coupure réseau, le Kernel qui ne démarre pas et la priorité de `tiers.txt`, en FR et EN.

**Sortie** — [Recette SC-071](quickstart.md#us71).

<a id="us72"></a>

## Phase 25 · [US72 · Guider, décider le plan et réduire sur le vrai Kernel en cas d’échec](spec.md#us72) · P1 · a + c

- [ ] T342 [US72] Tester dans `crates/inser-agents/src/store/tests/turns.rs` qu’une note de révision et une décision en vol sont relues à l’identique après reconstruction du store sur le même stockage, et qu’aucune décision ne repart seule.
- [ ] T343 [US72] Écrire un scénario `e2e/` sur Kernel réel qui gèle le harness après un guidage puis après une décision de plan, relance l’app et vérifie l’état « à vérifier » et l’absence de second envoi, en FR et en EN.
- [ ] T344 [US72] Jouer le tour 8 qui remplace le 7 et le plan remplacé depuis une seconde fenêtre sur Kernel 0.6.1 et 0.6.8, journaux du daemon à l’appui.
- [ ] T345 [US72] **[propriétaire]** Fournir un compte moteur d’essai ou valider un moteur local qui émet une mesure après réduction, puis jouer l’essai mesuré.

**Sortie** — [Recette SC-072](quickstart.md#us72).

<a id="us73"></a>

## Phase 26 · [US73 · Variante depuis un message sur un hôte qualifié](spec.md#us73) · P2 · b

- [ ] T346 [US73] Tester dans `crates/inser-agents/src/review/variant/tests.rs` qu’un double annonçant le protocole rend un reçu accepté par `verify`, qu’un rejeu du même identifiant ne crée rien et que sans annonce aucun `harness_fork_task` ne part.
- [ ] T347 [US73] Négocier l’annonce, transmettre point, choix de fichiers, non suivis et identifiant de variante, puis relire le reçu dans `crates/inser-agents/src/harness/client.rs` et `crates/inser-agents/src/store/history/variant.rs`. Comportement actuel inchangé sans annonce.
- [ ] T348 [US73] Ouvrir le brouillon de la variante sur la tâche créée par l’hôte, pas sur une session neuve du projet source, dans `crates/inser-agents-shell/src/session_panes/`.
- [ ] T349 [US73] **[amont]** Rejouer AC-73.1 à .3 sur un Kernel candidat qui sert AMONT-10.

**Sortie** — [Recette SC-073](quickstart.md#us73).

<a id="us74"></a>

## Phase 27 · [US74 · Citations exactes sur le vrai Kernel et une forge d’essai](spec.md#us74) · P1 · a + c

- [ ] T350 [US74] Écrire un scénario `e2e/` sur Kernel réel qui crée deux fils homonymes dans deux projets, cite trois mots du second et vérifie l’aperçu d’envoi, en échec tant que la carte ne rouvre pas la bonne source.
- [ ] T351 [US74] Ajouter au scénario une session citée puis supprimée sur Kernel réel et vérifier le signal « sa source n’existe plus » avant l’envoi.
- [ ] T352 [US74] **[propriétaire]** Fournir le dépôt d’essai, faire avancer la tête de la PR citée, puis passer le dépôt en privé ou l’archiver pendant la recette.
- [ ] T353 [US74] Jouer la recette complète en FR et en EN, dispense d’accord N3 comprise, captures jointes.

**Sortie** — [Recette SC-074](quickstart.md#us74).

<a id="us75"></a>

## Phase 28 · [US75 · Lier, suivre et lire une PR sur un vrai dépôt](spec.md#us75) · P1 · c + a

- [x] T354 [US75] Ajouter des tests qui rejouent des réponses GitHub réelles enregistrées (403 de quota avec `x-ratelimit-*`, seconde page de discussions en échec) dans `crates/inser-core/src/session_panel/pr_ci/tests.rs` et `crates/inser-core/src/session_panel/pr_discussions/tests.rs`, sans jeton ni donnée privée. *Fait le 18/12/2026 : 210c2ea.*
- [x] T355 [US75] **[propriétaire]** Préparer le dépôt d’essai public : règle de protection, workflow requis en échec et facultatif réussi, branches suivies par deux worktrees, PR à plus de 50 fils, créés par `gh` hors d’inser. *Fait le 18/12/2026 : dépôt d’essai préparé par `gh`.*
- [ ] T356 [US75] **[propriétaire]** Jouer AC-75.1 et AC-75.2 en FR et EN avec le relais `gh` journalisé, sans `INSER_MOCK_FORGE`, et consigner le nombre de lectures après l’arrêt.
- [ ] T357 [US75] **[propriétaire]** Jouer AC-75.3 en FR et EN, la résolution du fil faite sur github.com pendant la lecture, et relire les fils par `gh api` avant et après.

**Sortie** — [Recette SC-075](quickstart.md#us75).

<a id="us76"></a>

## Phase 29 · [US76 · Trois verdicts de revue avec un second compte](spec.md#us76) · P1 · c

- [ ] T358 [US76] Ajouter un test du journal où l’effet distant existe mais l’accusé manque, relu par la lecture de contrôle sans renvoi, dans `crates/inser-core/src/session_panel/pr_review/journal/tests.rs`, s’il n’est pas déjà couvert.
- [ ] T359 [US76] **[propriétaire]** Fournir le second compte d’essai, ses droits sur le dépôt d’essai et un compte sans droit, sur profils jetables séparés.
- [ ] T360 [US76] **[propriétaire]** Jouer AC-76.1 et AC-76.2 en FR et EN depuis le second compte, avec accord explicite avant chaque publication.
- [ ] T361 [US76] **[propriétaire]** Jouer AC-76.3 avec le relais `gh` qui tait la réponse, puis la résolution concurrente depuis le premier compte, et relire les fils par `gh api`.

**Sortie** — [Recette SC-076](quickstart.md#us76).

<a id="us77"></a>

## Phase 30 · [US77 · Lire une pile de trois PR sur GitHub](spec.md#us77) · P2 · c + a

- [ ] T362 [US77] Ajouter un test où `GhStackForge` reçoit une confirmation de changement de base et de PR enfant et n’émet aucune commande d’écriture, dans `crates/inser-core/src/session_panel/pr_stack/tests.rs`.
- [ ] T363 [US77] **[propriétaire]** Préparer la pile A, B, C sur le dépôt d’essai par `gh`, avec un workflow en échec sur A.
- [ ] T364 [US77] **[propriétaire]** Jouer AC-77.1 et AC-77.2 en FR et EN, la fusion et le reciblage faits sur github.com, la pile relue dans inser après chaque étape.
- [ ] T365 [US77] **[propriétaire]** Jouer AC-77.3 avec une boucle de bases ou une base modifiée pendant que l’app est fermée, et mettre à jour `docs/piles-pr.md` avec le résultat réel.

**Sortie** — [Recette SC-077](quickstart.md#us77).

<a id="us78"></a>

## Phase 31 · [US78 · Ports de deux worktrees joués dans l’app](spec.md#us78) · P1 · a

- [x] T366 [US78] Ajouter un test de relecture à la fermeture du terminal propriétaire, relevé daté et invalidé, dans `crates/inser-core/src/session_panel/servers_tests.rs`. *Fait le 18/12/2026 : 6aaf76b.*
- [x] T367 [US78] Corriger la relecture si le test échoue, sans changer l’attribution ni les droits d’arrêt existants. *Fait le 18/12/2026 : sans objet : le test était vert d’emblée.*
- [ ] T368 [US78] Jouer AC-78.1 à AC-78.3 en FR et EN sur Kernel réel avec deux worktrees, deux serveurs témoins et un processus tiers sur le port repris.

**Sortie** — [Recette SC-078](quickstart.md#us78).

<a id="us79"></a>

## Phase 32 · [US79 · Moteur d’aperçu fourni et preuve web rejouée](spec.md#us79) · P2 · à trancher + c

- [ ] T369 [US79] **[propriétaire]** Décider la provenance du moteur d’aperçu et le traitement des valeurs de champ, puis consigner la décision dans `docs/onglet-apercu.md` et `docs/preuve-web.md`.
- [ ] T370 [US79] Ajouter un test de vue sur l’alignement des lignes console sous « Erreurs à joindre » et un test de relecture qui signale un champ visible, dans `crates/inser-agents-ui/src/review/preview/tests.rs`.
- [ ] T371 [US79] Mettre en œuvre la décision dans `crates/inser-app/src/preview.rs` sans changer le refus d’un exécutable choisi par un projet ou une page.
- [ ] T372 [US79] **[propriétaire]** Jouer AC-79.1 à AC-79.3 en FR et EN avec le moteur retenu et un serveur témoin local.

**Sortie** — [Recette SC-079](quickstart.md#us79).

<a id="us80"></a>

## Phase 33 · [US80 · Sélecteur de fenêtres macOS et permission réels](spec.md#us80) · P1 · c

- [ ] T373 [US80] Ajouter dans `crates/inser-core/src/backend/window_capture/native.rs` un test par statut du pont non couvert (refus, annulation, fenêtre disparue, indisponible), chacun sans capture de secours.
- [ ] T374 [US80] **[propriétaire]** Préparer le Mac de recette : deux écrans, deux fenêtres témoins homonymes, permission accordée, build sans pont mcp-app-desktop.
- [ ] T375 [US80] **[propriétaire]** Jouer AC-80.1 à AC-80.3 à la main en FR et EN, permission accordée puis retirée, et relire chaque PNG final.

**Sortie** — [Recette SC-080](quickstart.md#us80).

<a id="us81"></a>

## Phase 34 · [US81 · Arrêt ciblé et départs du plan sûrs en cas d’échec réel](spec.md#us81) · P1 · a

- [ ] T376 [US81] Écrire un scénario `e2e/` sur Kernel réel qui passe au tour 5 puis confirme l’arrêt depuis la vue du tour 4, en échec tant que `not_running` et la liste relue ne sont pas observés.
- [ ] T377 [US81] Ajouter au scénario un gel puis un arrêt du harness pendant `harness_interrupt_agent` et pendant l’arrêt global, puis compter les interruptions dans le journal du daemon.
- [x] T378 [US81] **[propriétaire]** Identifier un profil réel sans `planControlProtocol` et un moteur hors `agentInterruptProtocol`, ou faire trancher le maintien de ces branches sur double. *Fait le 18/12/2026 : maintien sur double, faute de paquet réel concerné.*
- [ ] T379 [US81] Jouer la pause dans deux fenêtres et la reconnexion en FR et en EN sur Kernel 0.6.1 et 0.6.8, captures et journaux joints.

**Sortie** — [Recette SC-081](quickstart.md#us81).

<a id="us82"></a>

## Phase 35 · [US82 · Objectif et preuves d’essai liés à une révision réelle](spec.md#us82) · P1 · b + a

- [ ] T380 [US82] Tester en rouge qu’un `goal.checked` portant la révision annoncée prouve l’objectif et la colonne, et qu’un arbre seul ne prouve rien, dans `crates/inser-agents/src/store/tests/goals.rs` et `crates/inser-agents/src/review/missions/proofs_tests.rs`.
- [ ] T381 [US82] Négocier l’annonce, relier le contrôle au checkpoint et alimenter `record_goal_check` depuis le journal, dans `crates/inser-agents/src/store/goals.rs` et `crates/inser-agents/src/thread/changes/versions.rs`. Comportement actuel inchangé sans annonce.
- [ ] T382 [US82] Persister par profil l’accord et les contrôles relevés de chaque objectif, relus au démarrage, dans `crates/inser-agents/src/store/goals.rs`.
- [ ] T383 [US82] **[amont]** Rejouer l’objectif et la comparaison à trois essais, dont un échec, sur un Kernel candidat qui sert AMONT-11, `runtime.goal` activé par le propriétaire.

**Sortie** — [Recette SC-082](quickstart.md#us82).

<a id="us83"></a>

## Phase 36 · [US83 · Comparer trois moteurs et reprendre un essai sur le vrai Kernel](spec.md#us83) · P1 · a

- [ ] T384 [US83] Écrire un scénario `e2e/` sur Kernel réel à trois couples avec l’échec provoqué d’un départ, en échec tant que la reprise ciblée n’est pas observée.
- [ ] T385 [US83] Choisir et outiller la cause d’échec réel d’un seul départ sans toucher les deux autres, et vérifier la reprise dans `crates/inser-agents/src/store/tests/sessions/comparison.rs`.
- [ ] T386 [US83] Jouer lancement, échec, double clic, reprise et gel après admission sur Kernel 0.6.1 et 0.6.8, en FR et en EN, SHA de base des copies relevés.
- [ ] T387 [US83] **[propriétaire]** En option, rejouer la recette avec des comptes Codex et Claude d’essai.

**Sortie** — [Recette SC-083](quickstart.md#us83).

<a id="us84"></a>

## Phase 37 · [US84 · Appliquer un essai retenu sur le vrai Kernel](spec.md#us84) · P1 · b + a

- [ ] T388 [US84] Tester en rouge l’annonce, son absence, chaque refus distinct et un reçu relu après réponse perdue, dans `crates/inser-agents/src/review/actions/comparison_apply_tests.rs`.
- [ ] T389 [US84] Faire rendre `Conditional` à `KernelApply` sur l’annonce seulement, transmettre `applyId`, `expectedCheckpoint` et la cible relue, puis relire le reçu, dans `crates/inser-agents/src/review/actions/apply_host.rs`.
- [ ] T390 [US84] Ajouter à la voie `automation` une coupure de réponse après l’effet, absente d’une build de production, pour jouer l’accusé coupé et les deux fenêtres à l’écran.
- [ ] T391 [US84] **[amont]** Rejouer AC-84.1 à AC-84.3 en FR et EN sur un Kernel candidat qui sert AMONT-12.

**Sortie** — [Recette SC-084](quickstart.md#us84).

<a id="us85"></a>

## Phase 38 · [US85 · Assembler des contributions sur un hôte réel](spec.md#us85) · P2 · b + a

- [ ] T392 [US85] **[propriétaire]** Trancher avec US63 le retour ou l’abandon de l’assemblage dans le RPC, et consigner la décision dans `docs/assemblage-mission.md`.
- [ ] T393 [US85] Écrire en rouge le parcours d’un hôte asynchrone qui annonce `assemblyProtocol`, coupure après création comprise, dans les tests de `crates/inser-agents/src/harness/contract/assembly.rs`.
- [ ] T394 [US85] Rendre le contrat asynchrone avec E/S dans `inser-core` et retenir l’hôte réel sur l’annonce dans `crates/inser-agents/src/review/assembly.rs`. Mode manuel inchangé sans annonce.
- [ ] T395 [US85] **[amont]** Rejouer la mission complète, la coupure et la borne sur un Kernel candidat qui sert AMONT-13.

**Sortie** — [Recette SC-085](quickstart.md#us85).

<a id="us86"></a>

## Phase 39 · [US86 · Outils MCP réellement disponibles dans une session](spec.md#us86) · P2 · b + a

- [ ] T396 [US86] Tester en rouge une variante de `ToolsKnowledge` observée, datée et attachée à la tâche, son absence sans annonce et une réponse tardive écartée, dans `crates/inser-agents/src/settings/mcp/presence.rs`.
- [ ] T397 [US86] Lire la découverte annoncée et afficher les outils par session, FR et EN, dans `crates/inser-agents-settings/src/pages/mcp/sessions.rs`.
- [x] T398 [US86] Jouer le conflit de définition et la panne du serveur stdio local sur Kernel 0.6.8 réel, en FR et EN. *Fait le 18/12/2026 : joué sur Kernel 0.6.8 réel.*
- [ ] T399 [US86] **[amont]** Rejouer AC-86.1 sur un Kernel candidat qui sert AMONT-14.

**Sortie** — [Recette SC-086](quickstart.md#us86).

<a id="us87"></a>

## Phase 40 · [US87 · Autoriser un vrai connecteur et insérer son prompt](spec.md#us87) · P1 · a + c

- [ ] T400 [US87] **[propriétaire]** Choisir le serveur MCP de recette qui exige une autorisation et fournir, s’il le faut, son compte d’essai.
- [ ] T401 [US87] Étendre la recette GPUI au-delà de « prompts-lus » : formulaire, aperçu, insertion, annulation et révocation, en FR et EN, sur la vue de `crates/inser-agents-settings/src/pages/mcp/authorize.rs`.
- [ ] T402 [US87] Ajouter à `crates/inser-agents/src/settings/mcp/auth_tests.rs` les réponses réelles de `harness_mcp_login` et `harness_mcp_prompts` relevées sur 0.6.8, expurgées, et vérifier qu’elles se lisent sans état « forme inattendue ».
- [ ] T403 [US87] **[propriétaire]** Jouer AC-87.1 à AC-87.3 sur Kernel 0.6.8 réel avec le serveur retenu et le navigateur du Mac, journaux relus.

**Sortie** — [Recette SC-087](quickstart.md#us87).

<a id="us88"></a>

## Phase 41 · [US88 · Déclencher un travail depuis un vrai événement](spec.md#us88) · P2 · à trancher + c

- [ ] T404 [US88] **[propriétaire]** Trancher le point d’entrée et le premier connecteur (webhook exposé, relais hébergé ou relève authentifiée), en s’alignant sur la décision de transport de US62 si le service s’expose.
- [ ] T405 [US88] Écrire un test rouge : un fournisseur réel prouve identité et livraison stable sur des livraisons GitHub `workflow_run.completed` signées, dans `crates/inser-core/src/harness/triggers/adapters.rs`, puis le faire passer.
- [ ] T406 [US88] Ouvrir le `Dispatcher` dans le service avec `recover()` au démarrage, rendre l’éditeur de règles disponible dès qu’un connecteur réel est relié, garder `allow_runs` refusé, et finir le pluriel « step(s) » et la place du message d’erreur relevés en recette.
- [ ] T407 [US88] **[propriétaire]** Rejouer SC-088 sur le dépôt GitHub d’essai avec trois relivraisons et quatre livraisons non admissibles, captures FR et EN.

**Sortie** — [Recette SC-088](quickstart.md#us88).

<a id="us89"></a>

## Phase 42 · [US89 · Serveur MCP lu par un vrai assistant sur un vrai Kernel](spec.md#us89) · P2 · a + c

- [x] T408 [US89] Écrire un test rouge : la commande affichée par « Ouvrir la voie » démarre une session MCP stdio complète (`initialize`, `tools/list`, `list_sessions`) sans outil externe, dans `crates/inser-core/src/control_mcp/tests.rs`, puis la rendre verte selon le choix retenu.
- [x] T409 [US89] Vérifier que l’instantané `ControlSnapshot` construit dans `crates/inser-agents/src/settings/mcp/control.rs` reste réduit avec des sessions du Kernel réel (moteur, compte, titre absents), test à partir d’un journal réel anonymisé.
- [ ] T410 [US89] **[propriétaire]** Fournir un compte d’essai d’assistant tiers et brancher ce client sur un profil jetable servi par le Kernel réel.
- [ ] T411 [US89] **[propriétaire]** Rejouer SC-089 avec deux clients réels et un tour réel en cours, captures FR et EN.

**Sortie** — [Recette SC-089](quickstart.md#us89).

<a id="us90"></a>

## Phase 43 · [US90 · Actions MCP sur le vrai Kernel, arrêt ciblé et provenance](spec.md#us90) · P2 · b + a

- [ ] T412 [US90] Écrire un test rouge : une session créée par `admit_external` garde le client d’origine dans son fil après relecture du journal, dans `crates/inser-agents/src/store/approvals/external.rs`, puis l’afficher dans le fil, FR et EN.
- [ ] T413 [US90] **[propriétaire]** Trancher la persistance des droits et des reçus et le sort de `stop_turn` sur 0.6.1 et 0.6.8.
- [ ] T414 [US90] Passer le tour attendu à l’arrêt quand l’hôte annonce le protocole, dans `stop_with_ack` de `crates/inser-agents/src/store/connect.rs`, test sur double qui annonce AMONT-15 et non-régression sans annonce.
- [ ] T415 [US90] **[amont]** Rejouer SC-090 sur un Kernel candidat qui sert AMONT-15, avec un vrai client MCP.

**Sortie** — [Recette SC-090](quickstart.md#us90).

<a id="us91"></a>

## Phase 44 · [US91 · Bibliothèque : conflit, source manquante et retrait d’accès à l’écran](spec.md#us91) · P2 · a + c

- [ ] T416 [US91] **[propriétaire]** Trancher le cadre multi-auteur : deux profils sur une bibliothèque commune avec gestion des membres, ou requalification des critères au périmètre local.
- [ ] T417 [US91] Écrire un test GPUI rouge où la fiche signale une pièce manquante et propose comparaison ou variante sur conflit, dans `crates/inser-agents-shell/src/session_panel/dashboard/library.rs`, puis le faire passer.
- [ ] T418 [US91] Selon le choix, ouvrir la bibliothèque commune et exposer au propriétaire l’ajout et le retrait d’un membre via `Library::grant` et `Library::revoke`, textes FR et EN.
- [ ] T419 [US91] **[propriétaire]** Rejouer SC-091 avec les deux identités retenues, captures FR et EN.

**Sortie** — [Recette SC-091](quickstart.md#us91).

<a id="us92"></a>

## Phase 45 · [US92 · Document interactif produit par un vrai tour](spec.md#us92) · P2 · a + c

- [ ] T420 [US92] Écrire un test rouge : une réponse qui contient un document au format retenu produit la pièce `document.json` de type `application/vnd.inser.document+json` au moment de l’enregistrement, dans `crates/inser-agents/src/review/files/library.rs`, puis le faire passer.
- [ ] T421 [US92] Donner `.id()` et `.role()` aux blocs, notes, demandes et export de `DocumentView` dans `crates/inser-agents-ui/src/review/files_tab/document.rs` pour piloter la recette sans saisie aveugle.
- [ ] T422 [US92] Corriger le paragraphe « Raccord » de `docs/document-interactif.md` d’après `on_document_handoff` et ses tests `crates/inser-agents-ui/src/thread/composer/handoff_tests.rs`.
- [ ] T423 [US92] **[propriétaire]** Rejouer SC-092 sur un vrai tour, en FR puis en EN.

**Sortie** — [Recette SC-092](quickstart.md#us92).

<a id="us93"></a>

## Phase 46 · [US93 · Partager une version avec un invité réel](spec.md#us93) · P2 · à trancher + c

- [ ] T424 [US93] **[propriétaire]** Trancher le service de partage (service d’inser exposé ou relais hébergé) et la portée publique d’un lien, en reprenant la décision de transport de US62.
- [ ] T425 [US93] Jouer dès maintenant en GPUI, sur la simulation, le partage en commentaire, la v3 après partage et la révocation pendant la saisie, FR et EN, à partir de `crates/inser-agents-shell/src/session_panel/dashboard/library/guest.rs`.
- [ ] T426 [US93] Servir `inser.guest/1` par le service retenu à la place du refus `noService`, avec un test de contrat qui reprend les refus `notFound`, `readOnly`, `outside`, `revoked` et `expired` de `crates/inser-core/src/harness/guest.rs`.
- [ ] T427 [US93] **[propriétaire]** Rejouer SC-093 avec un invité sur un poste distinct, captures FR et EN.

**Sortie** — [Recette SC-093](quickstart.md#us93).

## Phase 47 · Clôture du lot

- [ ] T324 Rejouer le [comparatif](../../../reviews/2026-12-15-comparatif-agents.md) sur le commit final et justifier le nouvel état de chaque parcours visé.
- [ ] T325 Mettre à jour les tickets OpenTrack avec la preuve réelle de chaque US close, et la limite nommée de chaque US restée ouverte.
