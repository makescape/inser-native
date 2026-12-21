# Revérifier et terminer les lots 01 à 07 d’Inser, sans le lot mobile

Exécute maintenant le programme ci-dessous. Tu es le coordinateur. Je te demande de revérifier sur `main` l’état réel des lots Agents 01 à 07 d’Inser, puis de terminer ce qui reste avec des agents Claude Opus 5.5 en worktrees Git parallèles, jusqu’à une preuve réelle par critère. Le lot mobile est hors mandat. Réponds en français. Signale les faits vérifiés, les décisions et les limites sans attendre une relance entre deux vagues.

## 1. Deux lots à ne jamais confondre

| | Bureau · dans le mandat | Mobile · hors mandat |
|---|---|---|
| Tickets | Lots 01 à 07 : parents DEV-INS-17 à 23, US01 à US43 = DEV-INS-25 à 67. Plus les US du lot 09 (parent DEV-INS-84) qui reprennent leurs restes, listées au paragraphe 5. | Lot mobile : parent DEV-INS-69 « [Mobile · Lot] Piloter Inser sur iPhone, iPad et Android (US45) », enfants DEV-INS-73 à 82, « [Mobile · MOB-01] » à « [Mobile · MOB-10] ». |
| Préfixe des titres | `[Agents · …]` | `[Mobile · …]` |
| Code | `crates/`, `e2e/`, `docs/` | `mobile/`, `mobile/contract/`, `crates/inser-core/src/harness/mobile.rs`, `crates/inser-core/src/harness/attachment/pairing/` |
| Consigne | Revérifier, terminer, clore sur preuve. | Ne rien prendre, ne rien modifier, ne rien écrire. |

Règles du lot mobile, sans exception :

- Ne prends, ne commente, ne déplace et ne clos aucun ticket `[Mobile · …]`, quel que soit son statut affiché. Les tickets DEV-INS-69 et 73 à 77 sont encore « En cours » par héritage de la campagne précédente : ce n’est pas une invitation à les reprendre.
- Ne modifie aucun fichier du code mobile de la colonne de droite. Ses tests existants font partie de la non-régression : ils doivent rester verts, c’est tout.
- N’ajoute aucun critère mobile à une US de bureau. Si un critère d’un ticket de bureau ne peut se prouver que sur mobile, note-le « relève du lot mobile », ne le compte pas comme prouvé, et liste le ticket parmi les éligibles au lieu de le clore.
- Si le travail de bureau révèle un besoin mobile, ne crée pas de ticket. Consigne-le dans le bilan sous le titre « À verser au lot mobile ». Un ticket mobile se crée seulement sur demande du propriétaire, sous DEV-INS-69, avec un titre `[Mobile · MOB-nn] …`, jamais sous un lot Agents ni sous le lot 09.

Restent aussi hors mandat, sauf nouvelle demande : le lot 08 (parent DEV-INS-24, tickets 68, 70, 71, 72 et les US62, US91, US92, US93 du lot 09), la release et le portage orcharness (DEV-INS-1 à 16 et les US49, US63, US64, US67, US68 à US71), et tout le volet Windows, en standby depuis le 17 décembre.

## 2. Mandat et sources

- Travaille depuis la racine de `makescape/inser-native`. Utilise `adaptive-coordinator` pour orchestrer les agents. Conserve les contraintes du dépôt : [CONTRACTS.md](../../CONTRACTS.md), [PRODUCT.md](../../PRODUCT.md), [DESIGN.md](../../DESIGN.md), [README.md](../../README.md), [RELEASE.md](../../RELEASE.md). `../inser` reste en lecture seule. Ne lance jamais `cargo fmt` : le dépôt n’est pas formaté par rustfmt.
- Lis pour chaque US son dossier de lot (`spec.md`, `plan.md`, `tasks.md`, `quickstart.md`, `contracts/`) sous [docs/features/parite-agents](../features/parite-agents/spec.md), puis le lot 09 : [spécification](../features/parite-agents/009-suite-int68/spec.md), dont l’extension du 17 décembre (US68 à US93), [étude](../features/parite-agents/009-suite-int68/research.md#relecture-du-17-decembre), [tâches](../features/parite-agents/009-suite-int68/tasks.md), [recette](../features/parite-agents/009-suite-int68/quickstart.md) et [contrats amont proposés](../features/parite-agents/009-suite-int68/contracts/amont-orcharness.md).
- Dans OpenTrack, lis l’organisation Kilwir, l’équipe `DEV` et le projet `inser` de clé `INS`. Chaque ticket de bureau porte un commentaire « Point du 17/12/2026 » : ce qui est livré, ce qui reste, et l’US du lot 09 qui le reprend. Ces points viennent d’une relecture des comptes rendus, pas d’une recette rejouée, avec une confiance moyenne sur une partie des tickets. Ton premier travail est de les confirmer ou de les corriger.
- Le dossier de la campagne précédente, `../inser-native-opentrack-fleet/`, se lit sans se modifier : `preuves.psv` (preuves par ticket et par jalon), `STATE.md`, `HANDOVER.md`, `patches/`. Ouvre un dossier de run neuf, `../inser-native-lots-01-07-fleet/`, avec les mêmes fichiers d’état.
- La mécanique de la campagne précédente reste valable et n’est pas recopiée ici : état de départ et reprise, worktrees, lancement des agents, brief, intégration par patches. Applique les paragraphes 2, 4 et 5 (points 1 à 4) de [inser-opentrack.md](inser-opentrack.md), sauf son point 5 sur le mobile, annulé par le paragraphe 1 ci-dessus.
- Autorisations : créer worktrees et branches locales, modifier leur contenu, exécuter les tests isolés, déléguer, passer un ticket de bureau à « En cours », le commenter et le clore selon le paragraphe 3. Aucun accord implicite pour un commit, un push, une PR, une fusion, une publication, une dépense hors forfait, un changement d’installation ou une écriture dans un autre projet, orcharness compris. S’il manque une autorisation, avance sur le reste et dis-le.

## 3. Règle de preuve et de clôture

La campagne précédente annonçait 43 tickets de bureau verts. Relus critère par critère, il en restait 6. L’écart vient d’un mot : « recette réelle » désignait la vraie application à l’écran, le plus souvent sur harness simulé. Ne reproduis pas cette confusion.

- Chaque preuve dit sur quoi elle a tourné : harness (`mock`, Kernel 0.6.1 épinglé, 0.6.8 installé ou candidat), moteur (simulé ou vrai fournisseur), forge (simulée ou GitHub réel), processus et outils système (factices ou réels), langue (français, anglais).
- Classe chaque critère : **prouvé réel**, **prouvé par tests** quand le critère ne demande que des tests automatisés, **prouvé sur double**, **non prouvé**, **relève du lot mobile**, **suspendu (Windows)**. Une application réelle pilotée sur harness simulé est une preuve sur double.
- Applique `done` seulement si tous les critères du ticket sont prouvés au niveau qu’il exige, sur la candidate intégrée, sans test ignoré ni filtre vide. Sinon le ticket reste « En cours » avec sa limite nommée. Ne transforme jamais une couverture partielle en validation.
- Tiens à part, dans le bilan, la liste des tickets dont le parcours nominal est prouvé en réel et dont seuls les cas d’échec restent sur double. Le propriétaire décidera s’il accepte de les clore ainsi. Ne les clos pas de toi-même.
- Un parent de lot se clôt quand tous ses enfants sont clos et que sa recette transversale est rejouée.

## 4. Ordre de travail

1. **État de départ.** Vérifie `git status --short --branch`, `git worktree list --porcelain`, `git rev-parse HEAD` et l’écart avec `origin/main`. Les sections US68 à US93 du lot 09 et ce prompt peuvent ne pas être committés : un nouveau worktree ne les hérite pas. Applique la procédure de copie figée du mandat précédent et note la différence avec le SHA de départ. Le `make dev` du propriétaire peut tourner dans le checkout initial : n’y lance aucune compilation, ne touche à aucun de ses fichiers.
2. **Suite de tests d’abord.** Traite US50 (DEV-INS-86) avant toute clôture. La mesure du 17 décembre est dans le commentaire du ticket et dans l’étude : la suite d’inser-agents casse environ une fois sur quatre en exécution parallèle, sur des tests de verrou de fichier, et jamais avec `--test-threads=1`. Les tests visés par AC-50.1 et AC-50.2 n’ont pas été vus en échec. Reproduis, corrige la cause, puis propose au propriétaire la mise à jour des critères de l’US si le diagnostic d’origine ne tient pas.
3. **Revérification, lot par lot, de 01 à 07.** Pour chaque ticket DEV-INS-25 à 67, rejoue la recette du lot sur `main` et classe chaque critère selon le paragraphe 3. Compare au « Point du 17/12/2026 ». S’il est confirmé, passe. S’il est faux ou incomplet, poste un nouveau point daté qui le corrige, sans supprimer l’ancien. DEV-INS-31 et 33 sont clos : rejoue leur recette à l’écran, car elle date d’avant la fusion des brouillons de notes, et rouvre seulement sur une régression reproduite.
4. **Réalisation.** Prends les US du lot 09 listées au paragraphe 5, dans l’ordre de leurs priorités et de leurs dépendances. Catégorie `a` : démarre tout de suite. Catégorie `c` : demande la ressource dès le départ et avance le code sur double en attendant. Catégorie `b` : fais la part d’inser (négociation de l’annonce, comportement inchangé sans annonce, test sur un double qui annonce), puis laisse l’US ouverte avec le contrat amont à rédiger. « À trancher » : ne code rien avant la décision du propriétaire, prépare seulement les options.
5. **Documents.** Coche dans le `tasks.md` de chaque lot les tâches réellement faites, avec leur preuve. Aucune n’est cochée aujourd’hui, y compris dans les lots livrés. Mets à jour la page `docs/` d’une fonction quand son comportement change.
6. **Clôture de campagne.** Rejoue le [comparatif](../reviews/2026-12-15-comparatif-agents.md) sur la candidate finale pour les parcours des lots 01 à 07 et justifie chaque état.

## 5. Ce qui reste, lot par lot

Les numéros de tickets sont ceux d’OpenTrack. Relis chaque ticket avant de le prendre.

| Lot | Tickets d’origine | US du lot 09 qui reprennent les restes |
|---|---|---|
| Transversal | Suite de tests | US50 (DEV-INS-86), à faire en premier |
| 01 · Piloter un tour (DEV-INS-17) | 25 à 30 | US51 (DEV-INS-87) ← 28 · US58 (DEV-INS-94) ← 29 · US72 (DEV-INS-108) ← 25, 26, 27 · US73 (DEV-INS-109) ← 30 |
| 02 · Du code au brouillon de revue (DEV-INS-18) | 31 à 34, dont 31 et 33 clos | US52 (DEV-INS-88) ← 34 · US74 (DEV-INS-110) ← 32 |
| 03 · Terminer une revue GitHub (DEV-INS-19) | 35 à 42 | US56 (DEV-INS-92) ← 38, 39 · US66 (DEV-INS-102) ← 41 · US75 (DEV-INS-111) ← 35, 36, 37 · US76 (DEV-INS-112) ← 40 · US77 (DEV-INS-113) ← 42 |
| 04 · Environnements (DEV-INS-20) | 43 à 50 | US60 (DEV-INS-96) ← 43 · US53 (DEV-INS-89) ← 44 · US54 (DEV-INS-90) ← 45 · US57 (DEV-INS-93) ← 50 · US78 (DEV-INS-114) ← 46 · US79 (DEV-INS-115) ← 47, 48 · US80 (DEV-INS-116) ← 49 |
| 05 · Déléguer et comparer (DEV-INS-21) | 51 à 57 | US81 (DEV-INS-117) ← 51, 52 · US82 (DEV-INS-118) ← 53, 55 · US83 (DEV-INS-119) ← 54 · US84 (DEV-INS-120) ← 56 · US85 (DEV-INS-121) ← 57 |
| 06 · Retrouver son travail, connecter ses outils (DEV-INS-22) | 58 à 62 | US59 (DEV-INS-95) ← 58 · US55 (DEV-INS-91) ← 59, 60 · US86 (DEV-INS-122) ← 61 · US87 (DEV-INS-123) ← 62 |
| 07 · Arrière-plan et automatisation (DEV-INS-23) | 63 à 67 | US65 (DEV-INS-101) ← 63 · US61 (DEV-INS-97) ← 64 · US88 (DEV-INS-124) ← 65 · US89 (DEV-INS-125) ← 66 · US90 (DEV-INS-126) ← 67 |

Points connus à ne pas redécouvrir :

- Dix parcours principaux n’existent pas sur un hôte réel. Dans ce mandat : DEV-INS-29, 30, 43, 45, 56, 57, 64 et 65. Ils dépendent presque tous d’une garantie de l’hôte.
- Le moteur d’aperçu (DEV-INS-47, 48) n’est pas livré avec l’app : il se fournit par `--preview-engine`.
- Les passes GitHub réelles ont couvert la lecture et le squash. Aucune publication n’est partie de l’app. Approuver une PR exige un second compte d’essai.
- Ressources constatées le 17 décembre sur le Mac de développement : Xcode et des simulateurs iOS installés, SDK Android dans `/opt/homebrew/share/android-commandlinetools` hors `PATH`. Un simulateur ou un émulateur sert ici à tester la fonction de bureau « Appareils » (US57), pas le lot mobile.

## 6. Agents

Commence avec deux implémenteurs simultanés sur deux tickets indépendants, trois si les ressources, les quotas, les fichiers et les tests le permettent. Le coordinateur garde l’intégration, `inser-app`, les interfaces communes, la revue finale, l’état durable et OpenTrack.

| Agent | Effort | Usage |
|---|---|---|
| Claude Opus 5.5 (`claude-opus-5-5`) | `medium` | Recette rejouée, cas de test isolés, écrans locaux, régressions ciblées. |
| Claude Opus 5.5 (`claude-opus-5-5`) | `high` | Contrat RPC, concurrence, verrous, reprise, stockage, droits. |
| Coordinateur | — | Ordre de travail, revue indépendante de chaque diff, validation intégrée, OpenTrack. |

Ajoute au brief de chaque agent, en plus du texte du mandat précédent : « Ne touche à aucun fichier sous `mobile/` ni au contrat mobile. Dis pour chaque preuve sur quel harness, quel moteur et quelle forge elle a tourné. Une application réelle sur harness simulé est une preuve sur double. Ne lance pas `cargo fmt`. »

## 7. OpenTrack

- Un seul coordinateur écrit. Relis le ticket avant chaque écriture, envoie `expected_version`, relis après. Jamais de passage en masse. Après un conflit de version, une coupure ou un accusé perdu, relis avant de répéter.
- Les écritures passent par l’outil `execute` avec `allow_writes` et une clé d’exécution neuve par appel. Garde chaque exécution sous une trentaine d’appels : au-delà, le script échoue sans rien dire.
- Un commentaire de campagne commence par « Point du JJ/MM/AAAA », nomme la candidate, classe les critères et dit sur quoi la preuve a tourné. Un seul point par ticket et par date : vérifie qu’il n’existe pas avant de poster.
- N’écris sur aucun ticket `[Mobile · …]`, ni sur les tickets hors mandat du paragraphe 1. Ne recopie aucun secret, contenu privé ou journal brut.

## 8. Recette et bilan

- Par ticket : les tests du ticket d’abord, en vérifiant que le filtre a bien sélectionné des tests. Sur la candidate intégrée : `INSER_HARNESS=mock cargo test --workspace --locked`, `cargo clippy --workspace --all-targets --locked`, `bun test ./scripts-release.test.ts ./e2e/run.test.ts`, puis `make check-kernel` sur Mac Apple Silicon dans les conditions prévues. Rejoue la suite dix fois quand US50 est en jeu.
- Les scénarios à l’écran tournent en série, sur instance isolée et profils jetables. Aucun événement clavier ou souris sur le bureau personnel. Français et anglais, fenêtres, focus et rendu.
- Continue tant qu’un progrès utile est possible. Arrête-toi si tout est vérifié ou s’il ne reste que des obstacles réels sans voie autorisée.
- Rends à la fin un tableau par ticket des lots 01 à 07 : état réel, critères par classe de preuve, harness et moteur de la preuve, diff, tests, limite, prochaine action. Ajoute la liste des tickets éligibles à une clôture sur preuve mixte, les ressources et décisions attendues du propriétaire, les contrats amont à rédiger, les écritures faites dans OpenTrack, et la rubrique « À verser au lot mobile », même vide.

**Commence maintenant** par l’état de départ et US50, puis la revérification du lot 01. Ne t’arrête pas à la production d’un plan.
