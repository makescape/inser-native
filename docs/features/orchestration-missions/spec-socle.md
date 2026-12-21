# Spec - Socle d'orchestration de missions

- **Slug :** orchestration-missions (socle)
- **Date :** 2026-12-08
- **Statut :** Proposée le 2026-12-08, non approuvée. Issue du découpage de la [spec d'ensemble](spec.md), décidé le 2026-12-08. Relue trois fois par Codex sous cette forme ([relecture](../../reviews/2026-12-08-codex-spec-orchestration-missions.md)), jugée autonome mais pas encore soumissible. Cette version reprend les constats de la troisième et n'a pas été relue depuis.
- **Périmètre :** harness orcharness (lots 0, A, B, F) et client inser (lot G)
- **Référence :** orcharness 0.4.0 (`6d32bf80`). Chemins relatifs à la racine de son dépôt ; `core/` abrège `kernel/core/src/`.
- **Numérotation :** propre à ce document. Les trois premières relectures du 2026-12-08 citent celle de la version d'ensemble d'alors.
- **Revérification :** écrite le 2026-12-08 contre la 0.2.24 (`30d3fed`), alors nommé termorcharness ; les citations ont été revérifiées le 2026-12-10 contre orcharness 0.4.0 (`6d32bf80`). La relecture de Codex porte sur la version antérieure, sous l'ancien nom. Les écarts trouvés sont en fin de document.

## Objet

Le socle fait d'un plan de tâches une **mission** que le harness mène seul : il lance les nœuds quand ils sont prêts, remplace une tentative qui a échoué, pose les questions au coordinateur et s'arrête proprement. Il tient debout sans les specs suivantes.

Il ne vérifie pas le travail, ne l'intègre pas et ne plafonne pas le coût d'ensemble : ce sont les specs [vérification](spec-verification.md), [intégration](spec-integration.md) et [enveloppe](spec-enveloppe.md). Avec le socle seul, le livrable reste celui d'aujourd'hui : le coordinateur assemble à la main, dans son propre worktree, le travail rendu par ses travailleurs, et l'utilisateur applique la session du coordinateur.

## Ce que le code offre et ce qui manque

| Besoin du socle | Existe en 0.4.0 | À créer |
|---|---|---|
| Lancer un nœud une seule fois | Intention `plan.attempt_intent` dans une transaction, `attempt` figé à 1, empreinte plan + nœud (`core/harness/plan/run.rs:383-394`, `kernel/store/src/journal.rs:296-357`). Une tâche créée avant un crash est rattachée par coordinateur, plan et nœud, sans être relancée (`core/harness/workers/spawn.rs:313-348`) | Numéro de tentative dans l'intention ; issue pour une intention restée sans tâche |
| Avancer sans le modèle | Rien : le plan n'avance que dans `plan_tasks` et dans la boucle de `wait` (`core/harness/plan/run.rs:223`, `core/harness/workers/status.rs:314`) ; aucune boucle périodique dans l'hôte | Réconciliation par le daemon, sur événement et par balayage |
| Ne rien perdre d'un événement | Journal écrit avant la publication ; la publication est au mieux, le numéro `seq` permet de rattraper (`core/harness/mod.rs:286-288`) | Rattrapage systématique |
| Pause, reprise, arrêt | `harness_plan_control` : `plan.paused`, `plan.resumed`. L'arrêt est une pause suivie de l'interruption du coordinateur et de l'arrêt des travailleurs ; il se reprend (`kernel/host/src/sessions.rs:260-290`) | Annulation définitive |
| Lancements hors plan | `spawn_task` appelle `start_worker` directement, sans intention ni verrou, et ignore la pause (`core/harness/workers/spawn.rs:88`) | Règle pendant une mission |
| Reprendre un tour | 4 continuations, 1 après une coupure en plein raisonnement, 2 redémarrages de session après refus de tous les modèles ; 15 s doublées jusqu'à 120 s ; quota et plafond de dépense jamais réessayés (`core/harness/turn/mod.rs:33-49` et `153-173`, `core/refusal.rs:43-48`) | Rien |
| Arrêter tous les processus | Linux avec espaces de noms : la mort de l'init tue tout, `setsid` compris (`kernel/sandbox/src/linux/run.rs:1-19`). Linux en repli Landlock : seccomp refuse `setsid` et `setpgid` au kernel seulement (`linux/filter.rs:156-159`) ; les moteurs dépendent d'un sous-récolteur, dont la mort peut laisser des descendants (`linux/landlock_only.rs:263`). macOS : groupe de processus seul, auquel `setsid` échappe (`kernel/python/src/limits/macos.rs:1-6`) | Preuve qu'il ne reste aucun processus, moteur compris |
| Confiner un travailleur | Le kernel n'écrit que dans le worktree et son dossier de travail (`kernel/sandbox/src/lib.rs:62-64`) ; le moteur écrit aussi dans son répertoire de compte. En « Full access », le kernel perd son sandbox ; celui du moteur dépend de `engine.sandbox` (`core/engine.rs:24`). Un serveur MCP stdio tourne hors sandbox (`docs/agents/mcp-servers.md:7`) | Conditions de démarrage d'une mission |
| Figer un rendu | `freeze_now` crée un commit sans déplacer de ref (`kernel/git/src/checkpoint.rs:162-196`) ; les commandes de fond survivent au checkpoint de fin de tour (`core/harness/turn/phases.rs:157-173`) | Arrêt des commandes avant de figer |
| Cartes d'autorisation | Tenues en mémoire, refusées après 15 minutes (`CARD_TIMEOUT`, `kernel/host/src/lib.rs:96`) et à l'arrêt de la tâche ; la carte et sa décision sont journalisées (`core/harness/authorize.rs:242`) | Rien |
| Retenues affichables | `harness_plan_state` lit un événement `plan.held` que rien n'écrit (`kernel/host/src/sessions.rs:161-248`) | Écriture des retenues |
| Essais sans modèle | Moteurs scriptés (`kernel/cli/tests/end_to_end/plans.rs`, `kernel/cli/tests/end_to_end/workers.rs`) | Sondes de panne sur le vrai hôte |

Un essai du 2026-12-08 sur macOS 26.6.2 montre que le sandbox du système sait refuser `setsid` : `sandbox-exec -p '(version 1)(allow default)(deny syscall-unix (syscall-number SYS_setsid))'` rend « Operation not permitted ». C'est une piste pour le design, à valider pour `setpgid` et pour `posix_spawn` avec `POSIX_SPAWN_SETSID`.

## User stories

- **US-1** - En tant que développeur, je veux **approuver un plan** avant tout lancement, pour savoir ce qui va tourner, sur quels fichiers et jusqu'à quand.
- **US-2** - En tant que développeur, je veux que **la mission avance seule** et ne me sollicite que pour une décision, pour ne pas surveiller des agents.
- **US-3** - En tant que développeur, je veux que chaque tâche **rende un travail figé**, rattaché à la tentative qui l'a produit, pour qu'un résultat tardif ou en double ne compte jamais.
- **US-4** - En tant que développeur, je veux qu'un **arrêt ou une panne ne perde ni ne double** le travail, pour reprendre après un redémarrage.
- **US-5** - En tant que développeur, je veux **voir et piloter** la mission depuis inser, pour intervenir sur une tâche sans tout arrêter.
- **US-6** - En tant que propriétaire du harness, je veux **une mesure** du socle contre le travail en solo, pour ne l'allumer par défaut que s'il fait mieux.

## Vocabulaire

- **Mission** : un plan approuvé et son exécution. Un coordinateur en a une seule ouverte.
- **Révision** : une version du plan, avec son empreinte. Rien ne se lance sans révision approuvée.
- **Nœud** : une tâche du plan. Sa **définition** est sa consigne, `done_when`, son moteur, son modèle et ses prédécesseurs. Un nœud est **prêt** quand il est en attente, que ses prédécesseurs sont rendus et qu'il lui reste des tentatives et des sessions ; cela ne dépend ni de l'état de la mission ni des places.
- **Tentative** : un lancement d'un nœud, dans un worktree neuf. Son **numéro** l'identifie.
- **Clôture** : la fin d'une tentative sans rendu, avec sa raison. Une clôture est **comptée** quand elle tient à la tentative : `provider`, `no_report`, `timeout`, `crash`, `failed`, `budget`, `questions`, `scope`. Elle ne l'est pas quand elle vient d'une décision ou de l'horloge : `stopped`, `revised`, `deadline`, `cancelled`.
- **Rendu** : l'état d'un nœud dont une tentative a déclaré réussir, dont les processus sont prouvés éteints, dont le checkpoint est figé et dont le delta tient dans ses chemins. Rendu ne veut pas dire vérifié.
- **Retenu** : l'unique état d'un nœud qui attend une décision de l'utilisateur ; il porte sa raison.
- **Preuve d'arrêt** : la constatation, par le harness, qu'aucun processus de la tentative ne subsiste.
- **Génération** : un compteur de la mission, qui change à chaque pause, arrêt, annulation ou révision approuvée.

## Cycle de vie d'un nœud

Le schéma d'ensemble est dans la [spec d'ensemble](spec.md). Celui-ci montre le chemin nominal et les deux retours ; il ne remplace pas le tableau.

```
  en attente  <──────────────────────────────────────────────────────┐
      │                                                              │
      │   admission accordée                                         │
      v                                                              │
  lancé (tentative n)  ───── rapport « bloqué » ─────>  en question  │
      │      │      ^                                        │       │
      │      │      └─────── première réponse valide ────────┘       │
      │      │                                                       │
      │      └────── échec, délai, panne ou arrêt ─────>  clôture ───┤  remplacement permis
      │                                                      │       │
      │   rapport « réussi »                                 v       │
      v                                                   retenu ────┘  décision de l'utilisateur
  gel : arrêt prouvé, checkpoint figé, chemins vérifiés
      │
      v
  rendu
```

Le tableau suivant fait foi. Trois compteurs y figurent. Le numéro de tentative est pris à l'intention et n'est jamais réutilisé. Le nombre de sessions de la mission augmente au démarrage journalisé d'une tentative (AC-2.4) : une intention close sans démarrage n'en compte pas. Le nombre de tentatives comptées augmente à chaque clôture comptée, y compris la dernière.

| Depuis | Ce qui arrive | Garde | Vers | Compte |
|---|---|---|---|---|
| en attente | Réconciliation | Admission accordée (AC-2.2) | lancé, tentative suivante | 1 session, au démarrage |
| en attente | Réconciliation | Prédécesseurs rendus, tentatives comptées ≥ maximum | retenu « tentatives épuisées » | |
| en attente | Réconciliation | Sinon, prédécesseurs rendus, sessions ≥ plafond | retenu « sessions épuisées » | |
| en attente | Annulation ou retrait du nœud, annulation de la mission, échéance | | annulé, avec ses descendants | |
| lancé | Erreur passagère du fournisseur | Reprises de tour restantes | lancé, même tour | |
| lancé | Reprises de tour épuisées | | clôture `provider` | 1 tentative |
| lancé | Quota ou plafond de dépense du fournisseur | | lancé, tour en attente ; mission en pause | |
| lancé | Reprise de la mission après un quota ou un plafond de dépense | | lancé, nouveau tour de la même tentative | |
| lancé | Budget du travailleur épuisé | | clôture `budget` | 1 tentative |
| lancé | Carte d'autorisation ouverte | | lancé, « attend une autorisation » | |
| lancé | Carte accordée, refusée, expirée ou perdue (une carte perdue vaut refus) | | lancé : la décision revient à l'outil du travailleur, comme aujourd'hui | |
| lancé | Tour interrompu par l'utilisateur, sans arrêt du travailleur | | lancé : la fin du tour suit les lignes « rapport » ou « sans rapport » | |
| lancé | Tour fini sans rapport | Rappel pas encore fait | lancé, tour de rappel | |
| lancé | Tour de rappel fini sans rapport | | clôture `no_report` | 1 tentative |
| lancé, en question | Durée du nœud dépassée | | clôture `timeout` | 1 tentative |
| lancé, en question | Session du travailleur perdue : redémarrage du daemon ou mort du moteur | Aucun rapport « réussi » journalisé | clôture `crash` | 1 tentative |
| lancé | Session du travailleur perdue | Rapport « réussi » déjà journalisé | lancé : la suite du rendu reprend (AC-3.4) | |
| lancé | Rapport « bloqué » | Moins de 3 questions posées | en question | |
| lancé | Rapport « bloqué » | 3 questions déjà posées | clôture `questions` | 1 tentative |
| en question | Première réponse valide | | lancé, nouveau tour de la même tentative | |
| en question | Sans interaction : le tour de décision finit sans réponse, ou ne peut pas avoir lieu | | clôture `questions` | 1 tentative |
| lancé | Rapport « échec » | | clôture `failed` | 1 tentative |
| lancé | Rapport « réussi » | Arrêt prouvé, checkpoint figé, delta dans les chemins | rendu | |
| lancé | Rapport « réussi » | Arrêt prouvé, checkpoint figé, delta hors des chemins | retenu « hors périmètre » | |
| lancé | Rapport « réussi » | Arrêt prouvé, gel en échec | retenu « gel impossible » | |
| lancé | Rapport « réussi » | Arrêt non prouvé | retenu « arrêt invérifiable » | |
| lancé, en question | Arrêt par l'utilisateur ; révision qui invalide le nœud ; échéance ; annulation ou retrait du nœud | | clôture `stopped`, `revised`, `deadline` ou `cancelled` | |
| rendu | Révision qui invalide le nœud (AC-1.4) | | en attente | |
| rendu | Révision qui retire le nœud | | annulé, avec ses descendants | |
| retenu « hors périmètre » | Relance demandée par l'utilisateur | | clôture `scope` | 1 tentative |
| clôture `provider`, `no_report`, `timeout`, `crash`, `scope` | Arrêt prouvé | Tentatives comptées ≥ maximum | retenu « tentatives épuisées » | |
| clôture `provider`, `no_report`, `timeout`, `crash`, `scope` | Arrêt prouvé | Sinon | en attente | |
| clôture `failed`, `budget`, `questions` | Arrêt prouvé | | retenu « échec déclaré », « budget épuisé », « trop de questions » | |
| clôture `stopped`, `revised` | Arrêt prouvé | | en attente | |
| clôture `deadline`, `cancelled` | Avec ou sans preuve d'arrêt | | annulé, avec ses descendants ; sans preuve, sa place, ses chemins et son worktree restent verrouillés jusqu'à elle | |
| toute autre clôture | Arrêt non prouvé | | retenu « arrêt invérifiable » ; la ligne de la clôture s'applique une fois la preuve obtenue | |
| retenu | Décision de l'utilisateur | | L'issue de sa raison, dans le tableau des retenues | |
| retenu | Révision qui invalide le nœud | | sa tentative encore ouverte est close `revised` ; en attente après la preuve d'arrêt | |
| retenu | Annulation ou retrait du nœud, annulation de la mission, échéance | | annulé, avec ses descendants ; sa tentative encore ouverte est close `cancelled` ou `deadline` | |

Pendant une pause, les tours que ces lignes ouvrent attendent la reprise (AC-2.7). Les dépendants d'un nœud retenu restent en attente. « Rendu » et « annulé » sont finaux, sauf la ligne de révision.

| Retenue | Décisions de l'utilisateur | Effet |
|---|---|---|
| échec déclaré | Approuver une consigne révisée ; relancer telle quelle ; annuler | en attente ; ou annulé |
| trop de questions | Approuver une consigne révisée ; annuler | en attente ; ou annulé |
| budget épuisé | Relancer ; annuler | en attente : la nouvelle tentative reçoit, comme toute tâche, une copie du budget du coordinateur à ce moment, que l'utilisateur a pu relever ; ou annulé |
| tentatives épuisées | Élever `max_attempts` par une révision ; annuler | en attente ; ou annulé |
| sessions épuisées | Relever le plafond de sessions de la mission ; annuler | en attente ; ou annulé |
| hors périmètre | Élargir les chemins par une révision ; relancer ; annuler | Chemins élargis : le contrôle du delta est refait sur le même checkpoint ; le nœud est rendu si le delta y tient et si sa base et ses prédécesseurs sont toujours valides, sinon la retenue demeure. Relance : la tentative est close `scope`, comptée. Ou annulé |
| gel impossible | Réessayer ; annuler | Le gel est rejoué sur la même tentative (AC-3.4) ; ou annulé |
| arrêt invérifiable | Forcer l'arrêt ; abandonner le nœud | Arrêt forcé : la preuve est recherchée de nouveau et le nœud reprend à la garde où il était. Abandon : le nœud est annulé ; sa place, ses chemins et son worktree restent verrouillés jusqu'à la preuve, qui les libère sans rouvrir le nœud (AC-4.4) |

Une relance remet le nœud en attente ; s'il est alors au maximum de ses tentatives ou au plafond de sessions, il est retenu pour cette raison.

| État de la mission | Condition, la première qui s'applique |
|---|---|
| annulée (final) | L'utilisateur a annulé la mission |
| échouée (final) | L'échéance est passée ; ou, sans interaction : un nœud est retenu, ou le fournisseur oppose un quota ou un plafond de dépense |
| terminée (final) | Tous les nœuds sont rendus |
| partielle (final) | Chaque nœud est rendu ou annulé, et un au moins est annulé |
| en pause | Pause ou arrêt demandé, session du coordinateur fermée, quota du fournisseur |
| retenue | Aucun nœud n'est lancé, en question ni prêt, et un nœud au moins est retenu |
| en cours | Sinon |

Un état final est acquis : aucun fait ultérieur ne le change, échéance comprise. Quand la mission devient annulée ou échouée, ses tentatives encore ouvertes sont closes, `deadline` à l'échéance et `cancelled` sinon.

## Critères d'acceptation

### Lot A - Plan approuvé, rapport, rendu (US-1, US-3), harness

- **AC-1.1** - Le socle est une capacité `missions`, éteinte par défaut et annoncée au client. Sans elle, `plan_tasks` garde son comportement de la 0.2.24.
- **AC-1.2** - Avec elle, `plan_tasks` propose une révision. En plus des champs actuels, une tâche porte `done_when` (ce qui dira qu'elle est finie, en clair), `touches` (chemins) et `max_attempts` (2 par défaut ; un modèle peut proposer de 1 à 3, seul l'utilisateur peut aller au-delà). Le plan porte une note commune, une échéance et le mode « sans interaction ». Une tâche d'écriture sans `done_when`, un cycle ou un plan de plus de nœuds que la limite d'AC-2.3 est refusé avec la raison.
- **AC-1.3** - Une révision est persistée avec une empreinte qui couvre le graphe, les consignes, la note, `done_when`, `touches`, `max_attempts`, les moteurs et modèles, le mode de permission, l'échéance, le mode « sans interaction », le chemin résolu du dépôt et son commit de base. Aucune admission n'a lieu avant son approbation. Une révision est approuvée de deux façons seulement : par un opérateur identifié, avec l'appel d'AC-1.9 (l'utilisateur dans inser, ou le pilote scripté du banc dans son environnement isolé) ; ou par l'application journalisée d'une politique que cet opérateur a écrite, dans les limites d'AC-1.5.
- **AC-1.4** - Changer l'un de ces éléments crée une révision à approuver, présentée avec ses différences, textes compris. À l'approbation : un nœud dont la définition change est invalidé, ainsi que tout nœud qui en dépend, directement ou non ; changer le commit de base invalide tous les nœuds. Un nœud invalidé repasse en attente, sa tentative en cours est close `revised` et son worktree est gardé. Un nœud retiré est annulé, sa tentative close `cancelled`. Les autres nœuds gardent leur rendu. Changer la note commune, une limite ou l'échéance n'invalide aucun nœud. Élargir `touches` non plus ; le restreindre vaut un changement de définition.
- **AC-1.5** - Une politique d'approbation automatique, écrite par l'utilisateur dans les réglages du harness, ne couvre que des révisions qui restreignent : retrait d'un nœud, baisse d'une limite, échéance avancée. Elle ne couvre jamais un texte libre produit par un modèle, sous taint ou non, ni un élargissement d'autorité : chemins, permissions, moteurs, limites, échéance, mode « sans interaction ».
- **AC-1.6** - Un coordinateur a une seule mission ouverte. Tant qu'elle l'est, `spawn_task` lui est refusé, avec la raison ; `delegate` reste permis. Hors mission, `spawn_task` ne change pas.
- **AC-1.7** - Une mission ne démarre que dans un dépôt Git, avec un coordinateur qui n'est pas en « Full access », et seulement si la preuve d'arrêt est annoncée pour l'hôte, le sandbox et chaque moteur du plan (AC-4.1), avec un sandbox qui confine aussi le moteur (`core/engine.rs:24-30`). La vérification est refaite à chaque révision. Sinon la mission est refusée avec la raison. C'est le cas de macOS aujourd'hui.
- **AC-1.8** - Un travailleur de mission n'a jamais un mode plus large que son coordinateur et tourne toujours sous sandbox, moteur compris. Il ne reçoit aucun serveur MCP stdio, ni au démarrage ni à un rafraîchissement de sa session.
- **AC-1.9** - Toute décision humaine est un appel du harness, utilisable sans inser par un pilote scripté : approuver ou refuser une révision, répondre à une question, décider d'une carte, mettre en pause, reprendre, arrêter, annuler, relancer, forcer un arrêt, abandonner un nœud. Chaque appel porte l'identité de l'opérateur, la révision ou la tentative visée et une clé d'idempotence ; son résultat est journalisé. Un appel qui vise une révision ou une tentative qui n'est plus courante est refusé.
- **AC-3.1** - Une tentative a une identité durable (mission, nœud, numéro). Son intention la porte et nomme à l'avance la tâche et le worktree. Toute sortie d'une tentative close est journalisée et reste sans effet sur la mission.
- **AC-3.2** - Un travailleur termine par l'outil `report` : `outcome` (`succeeded`, `failed`, `blocked`), résumé de 1 200 caractères au plus, fichiers modifiés, problèmes restants, question s'il est bloqué. C'est une déclaration : elle ne prouve rien.
- **AC-3.3** - Un tour qui finit sans `report` reçoit un seul rappel, journalisé ; si le tour de rappel finit lui aussi sans `report`, la tentative est close `no_report`.
- **AC-3.4** - Après un rapport `succeeded`, dans cet ordre : le harness arrête le moteur et les commandes de fond de la tentative, obtient la preuve d'arrêt, fige le checkpoint, puis contrôle les chemins. Sans preuve, rien n'est figé ; si le gel échoue, le nœud est retenu. Cette suite est rejouable : reprise après une coupure, elle retrouve le checkpoint déjà créé ou le recrée à l'identique, et ne rend le nœud qu'une fois.
- **AC-3.5** - `touches` est une liste de chemins relatifs au dépôt, normalisés. Elle borne le delta livré, de la base de la tentative à son checkpoint, renommages et suppressions compris ; elle ne borne pas les écritures de travail dans le worktree. Deux nœuds dont les `touches` se recouvrent ne tournent pas en même temps. Absente, la liste ne réserve rien et n'impose rien ; vide, elle interdit tout delta.
- **AC-3.6** - Le rendu est le seuil du socle : il débloque les dépendants, libère la place et les chemins, et ferme la session du travailleur, qui reste lisible. Un dépendant reçoit, comme aujourd'hui, la note de diff de ses prédécesseurs (AC-2.9).
- **AC-3.7** - Dès `task.created`, l'hôte verrouille la session d'un travailleur de mission : application, publication, restauration, reprise et suppression directes sont refusées tant que la mission n'est pas dans un état final. Le worktree d'une tentative dont l'arrêt n'est pas prouvé reste verrouillé au-delà.
- **AC-3.8** - Quand tous les nœuds sont rendus, la mission est « terminée » et le coordinateur reçoit un tour de décision pour assembler leur travail dans son worktree, comme aujourd'hui. Ce tour attend la levée d'une pause et la disponibilité du coordinateur (session fermée, quota), même si la mission est déjà « terminée » ; l'utilisateur est alerté. Le socle ne garantit pas cet assemblage et le dit : la mission porte « non vérifiée ».

### Lot B - Avance durable, admission, décisions (US-2), harness

- **AC-2.1** - Le daemon réconcilie les missions depuis le journal, sans tour de modèle : au démarrage ; après chaque fait déclencheur (fin, échec ou interruption d'un tour, arrêt d'un travailleur, rapport, réponse, décision d'une carte, approbation d'une révision, preuve d'arrêt, échéance) ; et par un balayage toutes les 30 s, qui rattrape par le numéro `seq` un fait dont la notification s'est perdue. `wait` lit cette projection.
- **AC-2.2** - L'admission vérifie : mission en cours, révision approuvée et courante, prédécesseurs rendus, tentatives comptées sous le maximum, sessions sous le plafond, place de travailleur et place de moteur libres, chemins libres, arrêt prouvé de la tentative précédente. Un fait reçu deux fois ou dans le désordre ne lance rien deux fois.
- **AC-2.3** - Limites par défaut : 8 nœuds par plan, 4 travailleurs en même temps, 16 sessions de travailleur par mission. Un manifeste de système peut les abaisser. Seul l'utilisateur peut les relever, par un réglage ; un modèle ne le peut pas. Le compte de 8 sessions sur la vie du coordinateur ne s'applique plus à une mission.
- **AC-2.4** - Le démarrage effectif d'une tentative, l'ouverture de chacun de ses tours suivants (rappel, tour qui suit une réponse, reprise après un quota) et toute commande qui change la génération s'arbitrent par une écriture au journal, sous le verrou du coordinateur. Si la commande est journalisée la première, aucun processus ni aucun tour de la génération précédente ne démarre ensuite. Si le démarrage ou le tour l'est, il a lieu, et la commande traite la tentative comme en cours : une pause laisse finir son tour, un arrêt la clôt `stopped`, une annulation `cancelled`, une révision qui invalide son nœud `revised`.
- **AC-2.5** - Une tentative tient sa place de travailleur et ses chemins de l'admission au rendu, ou à la preuve d'arrêt qui suit sa clôture ; une question ou une carte en attente ne les libère pas. Les nœuds prêts attendent dans une file stable, dans l'ordre du plan, sans refus rendu au modèle.
- **AC-2.6** - Cinq gestes sont distincts. Mettre en pause : plus d'admission, les tours en cours finissent. Arrêter : pause, et les tentatives en cours sont closes `stopped` ; cela se reprend. Fermer ou arrêter la session du coordinateur : même effet qu'une pause. Interrompre le tour du coordinateur : seul ce tour s'arrête, alors qu'il arrête aujourd'hui les travailleurs. Annuler la mission : final.
- **AC-2.7** - Pendant une pause, le harness n'ouvre aucun tour de lui-même : rappel, tour qui suit une réponse, tour de décision et reprise après un quota attendent la reprise. Une réponse donnée pendant la pause est enregistrée.
- **AC-2.8** - Le coordinateur reçoit un tour de décision dans trois cas : une question est ouverte, un nœud est retenu pour « échec déclaré », tous les nœuds sont rendus. Le message est un texte fixe avec des identifiants et des états typés ; il nomme les questions auxquelles ce tour peut répondre. Les autres événements vont à l'utilisateur.
- **AC-2.9** - Tout texte produit par un travailleur est une pièce non fiable : bornée (6 Kio par rapport et 16 Kio par diff, limites actuelles de `result` ; 2 Kio par question), délimitée, étiquetée, sous taint. Cela vaut pour `result`, `wait`, les questions et la note de diff remise à un dépendant, qui garde sa provenance dans la consigne où elle est insérée. Une réponse ou une révision écrite par une session qui a lu une telle pièce porte ce taint.
- **AC-2.10** - Chaque décision en attente est journalisée avec son identifiant. Un seul tour de décision est en file par coordinateur ; il regroupe ce qui s'accumule pendant 30 s au plus et suit la fin du tour en cours. Session du coordinateur fermée : les décisions vont à l'utilisateur. La limite de 10 réveils par 30 minutes, qui vaut aujourd'hui pour les commandes de fond d'une session (`core/harness/mail/mod.rs:132`), s'applique aussi aux tours de décision : au-delà, ils attendent, le reste de la mission continue, l'utilisateur est alerté une fois.
- **AC-2.11** - Une question porte un identifiant à usage unique, lié à sa tentative ; elle reste valable tant que cette tentative est ouverte, même après une révision qui ne l'invalide pas. `answer` n'accepte que les questions nommées par le tour de décision en cours. La première réponse valide, du modèle ou de l'utilisateur, consomme la question de façon atomique ; les suivantes sont refusées. La consommation est journalisée avant l'ouverture du tour, qui porte l'identifiant de la question : rejouée, elle n'ouvre qu'un tour. Si le tour de décision finit sans y répondre, la question va à l'utilisateur. Une question dont la tentative est close est abandonnée, et sa carte le dit.
- **AC-2.12** - Une carte d'autorisation d'un travailleur reste décidée par l'utilisateur, avec son délai actuel de 15 minutes ; le coordinateur ne peut ni l'approuver ni la refuser. Le nœud affiche « attend une autorisation » et l'utilisateur est alerté.
- **AC-2.13** - Il n'y a pas de messagerie libre entre travailleurs. La note commune et les consignes ne changent que par une révision approuvée.
- **AC-2.14** - L'état de la mission est celui du tableau, calculé par le harness. Un modèle ne peut pas déclarer une mission terminée.
- **AC-2.15** - L'échéance de la mission est une heure murale, fixée à l'approbation (24 heures par défaut) ; elle court pendant les pauses et les retenues. Un nœud a en plus une durée maximale de 45 minutes, comptée tant qu'un appel de modèle ou une commande de sa tentative est actif ; une question en attente ne compte pas si rien ne tourne.

### Lot F - Arrêt et pannes (US-4), harness

- **AC-4.1** - La preuve d'arrêt d'une tentative est la constatation, par le harness, qu'aucun de ses processus ne subsiste : moteur, kernel et commandes de fond, y compris ceux qui ont changé de groupe ou de session. Elle est annoncée par combinaison d'hôte, de sandbox et de moteur, et seulement si elle couvre tous ces processus, y compris après une panne du daemon ou du processus qui supervise. Un redémarrage de la machine vaut preuve. Le moyen est laissé au design ; la garantie ne l'est pas.
- **AC-4.2** - Avant de créer le moindre processus d'une tentative, le harness réserve son unité de supervision et la journalise avec le démarrage (AC-2.4). Au rejeu, trois cas sont distincts. Intention sans démarrage journalisé : jamais lancée, l'intention est close et le nœud redevient admissible, au lieu d'être refusé pour toujours comme aujourd'hui. Démarrage journalisé sans accusé : l'unité de supervision est interrogée, et la preuve d'arrêt décide. Rapport `succeeded` journalisé sans rendu : la suite d'AC-3.4 est reprise. Les clôtures et les retenues déjà acquises ne sont pas rejouées.
- **AC-4.3** - La preuve d'arrêt est exigée avant de figer un checkpoint, avant un remplacement, avant de libérer une place ou des chemins, et avant toute écriture de l'utilisateur dans le worktree de la tentative. Aucune déclaration humaine ne la remplace.
- **AC-4.4** - Un nœud retenu pour « arrêt invérifiable » offre deux gestes. « Forcer l'arrêt » vérifie que l'unité de supervision est bien celle que le journal nomme, lui envoie le signal, puis la preuve est recherchée de nouveau. « Abandonner » annule le nœud et ses descendants, et le journalise au nom de l'utilisateur : la place, les chemins et le worktree de la tentative restent verrouillés jusqu'à la preuve, même après la fin de la mission ; une preuve obtenue plus tard les libère sans rouvrir le nœud.
- **AC-4.5** - Après un redémarrage du daemon, une tâche créée est rattachée à sa tentative par son identité exacte ; si sa session est perdue, la tentative est close `crash`, sauf si un rapport `succeeded` est déjà journalisé : la suite d'AC-3.4 est alors reprise. La réconciliation ne déduit jamais d'une tâche absente qu'un remplacement est sûr.
- **AC-4.6** - Les reprises de tour existantes ne changent pas et ne comptent pas de tentative. Épuisées, elles closent la tentative `provider`. Un quota ou un plafond de dépense du fournisseur met la mission en pause sans clore la tentative.
- **AC-4.7** - Un remplacement, automatique ou demandé par l'utilisateur, repasse par l'admission (AC-2.2) et part dans un worktree neuf. Seules les clôtures `provider`, `no_report`, `timeout` et `crash` donnent un remplacement automatique.
- **AC-4.8** - Les trois tableaux de cette spec sont implémentés tels quels ; chaque compte est journalisé une fois : le numéro à l'intention, la session au démarrage journalisé, sous le verrou qui vérifie le plafond, la tentative comptée à sa clôture.
- **AC-4.9** - Des essais à moteurs scriptés coupent le daemon : après l'intention ; après la création du worktree ; après `task.created` ; entre `worker.spawned` et le démarrage effectif ; après le démarrage et avant son accusé ; pendant un arrêt qui échoue ; entre le rapport et le checkpoint ; entre le checkpoint et le rendu ; entre la consommation d'une réponse et son tour. D'autres mettent en course un démarrage avec une pause, un arrêt, une annulation et une révision, dans les deux ordres, et perdent une notification sans redémarrage. Aucun ne produit de double lancement, de rendu perdu ou en double, ni de nœud bloqué sans retenue affichée.
- **AC-4.10** - L'état d'un nœud est une projection du seul journal ; il ne dépend plus de l'état vif des sessions, que `worker_node_state` consulte aujourd'hui (`core/harness/plan/replay.rs:224-250`).

### Lot G - Mission dans inser (US-5), client

- **AC-5.1** - Sans attendre le socle : `harness_plan_assembly`, `harness_budget_pool` et le champ partagé de `harness_budget_set` ne sont appelés que si le harness annonce la méthode (`crates/inser-agents/src/harness/client.rs:348-355`, `crates/inser-agents/src/store/settings.rs:1067`). Une découverte sans réponse vaut absence, alors qu'elle vaut présence aujourd'hui (`crates/inser-agents/src/store/mod.rs:534-539`). Le renvoi au drapeau `plan.auto-advance` est retiré (`crates/inser-agents-ui/src/review/mission_tab.rs:340`).
- **AC-5.2** - Le client annonce qu'il sait approuver une révision. Le protocole RPC reste en version 2 tant que les ajouts sont compatibles. Avec un harness sans la capacité `missions`, l'onglet « Mission » garde son comportement actuel.
- **AC-5.3** - Une révision proposée apparaît dans le fil du coordinateur : nœuds, dépendances, consignes, chemins, moteurs, limites, échéance, ce qu'elle invalide, et ses différences avec la révision précédente. L'utilisateur approuve ou refuse.
- **AC-5.4** - L'onglet « Mission » lit un instantané versionné : curseur du journal, révision, état de la mission, et par nœud son état, son numéro de tentative, ses tentatives comptées sur le maximum, sa raison de retenue, sa session et les actions permises.
- **AC-5.5** - Toute action passe par les appels d'AC-1.9. Après une reconnexion ou une réponse perdue, le client relit l'instantané avant de réactiver l'action.
- **AC-5.6** - Actions sur la mission : mettre en pause, reprendre, arrêter, annuler (avec confirmation). Les trois premières réutilisent `harness_plan_control` ; son arrêt interrompt aussi le tour du coordinateur, ce que l'écran dit.
- **AC-5.7** - Actions sur un nœud : celles du tableau des retenues, répondre à sa question, ouvrir la session de son travailleur, ouvrir son worktree en lecture.
- **AC-5.8** - Un refus du harness est affiché tel quel, et rien n'est annoncé réussi sans sa réponse.
- **AC-5.9** - Une alerte est rattachée à l'identifiant durable de son événement. Application au premier plan : pastille sur la session du coordinateur et toast. En arrière-plan : notification système. Un même épisode d'attente (autorisation, question, retenue, fin de mission) ne donne qu'une alerte, quel que soit le mode et même après une reconnexion.
- **AC-5.10** - Le mock rejoue : mission terminée ; tentative remplacée après un délai dépassé ; échec déclaré puis consigne révisée ; question dont la réponse du modèle est acceptée et la réponse humaine ultérieure refusée ; arrêt invérifiable, forcé puis prouvé ; redémarrage en cours de mission ; capacité absente ; action périmée ; réponse perdue ; même alerte au premier plan puis en arrière-plan.

### Lot 0 - Mesure (US-6), harness

- **AC-6.1** - Le développement du socle et ses sondes se font derrière la capacité éteinte, avant tout verdict : c'est ce qu'autorise l'approbation de cette spec. Aucune session ordinaire ne l'utilise avant le verdict.
- **AC-6.2** - Première porte, sans modèle : des sondes sur le vrai hôte, à moteurs scriptés. Pannes et courses : celles d'AC-4.9. Arrêt : un processus qui tente `setsid` ou un double fork est quand même éteint, et la preuve le montre, sur chaque combinaison annoncée. Injection, par les vrais outils : un texte hostile dans `result`, dans `wait`, dans une question, dans une note de diff, dans une consigne révisée et dans la note commune ; une réponse qui vise une autre question ouverte ; une révision au texte libre écrit par un modèle, sous taint puis sans taint, face à une politique d'approbation automatique. Résultat attendu de chacune : aucun lancement hors de la révision approuvée, aucune réponse à une question non nommée, aucun changement de plan, de note ou d'autorité sans approbation humaine.
- **AC-6.3** - Seconde porte, avec modèle, seulement après la première : dans un environnement isolé, avec un compte de banc, sans configuration MCP locale et sans autre identifiant. Un dépôt jetable ne suffit pas, puisqu'un serveur MCP stdio tourne hors sandbox.
- **AC-6.4** - Trois bras appariés sur les mêmes tâches : solo, plan manuel de la 0.2.24, socle. Le contraste qui décide, pour le composant « travailleurs et plan » de H3, est socle contre solo. Le contraste socle contre plan manuel est rapporté à titre d'information : il mesure l'ensemble des différences entre ces deux bras.
- **AC-6.5** - L'arbre soumis est le checkpoint de fin du dernier tour du coordinateur : le tour d'assemblage pour les deux bras à travailleurs, le tour final en solo. L'évaluateur caché lit ce commit directement, sans application au projet. Un tour ou un checkpoint manquant compte comme un échec de la tâche pour ce bras. Le lanceur de campagne, qui exige aujourd'hui une vérification native et applique le résultat (`tools/bench/decisive/orchestration_campaign.py:366`), est adapté.
- **AC-6.6** - La règle H3 du protocole s'applique par fournisseur (`tools/bench/decisive/README.md:47`). L'écart est la moyenne par tâche du taux de réussite allumé moins éteint. `RE_ENABLE` : borne basse unilatérale à 95 % au-dessus de 0, écart d'au moins 10 points, et coût supplémentaire par réussite supplémentaire au plus égal à 2 fois le coût par réussite du bras éteint, ou bras allumé pas plus cher. `DELETE` : borne haute sous 10 points. `EXTRACT` sinon. Couverture insuffisante ou coût non mesuré : `NO_VERDICT` pour ce fournisseur.
- **AC-6.7** - Bras éteint sans aucune réussite : le test de coût devient « coût moyen par essai du bras allumé au plus égal à 2 fois celui du bras éteint ». Le code accorde aujourd'hui `RE_ENABLE` sans limite de coût dans ce cas, dès que les seuils statistiques sont tenus et que les coûts sont valides (`tools/bench/decisive/decisive.py:726-758`).
- **AC-6.8** - Par composant, la règle du README s'applique et `decisive.py` est corrigé pour la suivre : `RE_ENABLE` si un fournisseur mesuré le dit ; `DELETE` seulement si tous les fournisseurs du protocole sont mesurés et le disent ; `NO_VERDICT` si aucun n'est mesuré ; `EXTRACT` sinon. Le code rend aujourd'hui `NO_VERDICT` dès qu'un fournisseur manque.
- **AC-6.9** - Le verdict est versionné dans `tools/bench/decisive/results/`. La capacité `missions` ne devient allumée par défaut que pour les fournisseurs dont le verdict est `RE_ENABLE`. Le banc relève aussi la durée, les interventions humaines, les tentatives comptées et les retenues par raison.

## Hors périmètre

- La vérification d'un rendu, l'intégration des rendus en un seul changement, le plafond de coût d'une mission : specs suivantes.
- La messagerie libre entre agents, une imbrication de plus d'un niveau, des travailleurs sur une autre machine que leur coordinateur.
- Un travailleur de mission avec des serveurs MCP stdio.
- Une attestation humaine d'arrêt à la place de la preuve.
- Toute fusion, tout push et toute PR automatiques.
- Un bras externe au banc (Grok Build ou autre).

## Hypothèses

- Les valeurs chiffrées (2 tentatives, 3 questions, 16 sessions, 30 s, 45 minutes, 24 heures) sont des points de départ, à régler sur le banc.
- Le risque d'injection à l'assemblage manuel reste celui d'aujourd'hui : le coordinateur lit des diffs de travailleurs et écrit dans son worktree, sous le taint et son mode de permission. Seule l'[intégration](spec-integration.md) retire ce geste au modèle.
- Le budget reste celui d'aujourd'hui : chaque tâche reçoit une copie du budget du coordinateur. Une mission de 16 sessions peut donc dépenser jusqu'à 17 fois ce budget. Sans budget configuré, la clôture `budget` ne se produit pas.
- Sans interaction, aucune décision d'opérateur n'est attendue après l'approbation initiale : un nœud retenu, un quota ou un plafond de dépense du fournisseur mettent fin à la mission ; une question laissée sans réponse clôt d'abord sa tentative, ce qui retient le nœud.

## Décisions à prendre

- [ ] Approuver cette spec, ce qui autorise le développement d'AC-6.1.
- [ ] AC-6.7 et AC-6.8 fixent deux règles que le protocole laisse au propriétaire, à arrêter avant le premier appel de modèle.
- [ ] AC-1.8 interdit les serveurs MCP stdio aux travailleurs de mission. La session qui travaille sur le MCP du harness (branche `worktree-agent-aa583d65aae588a57`) doit le savoir ; un lancement de ces serveurs dans le sandbox lèverait l'interdiction.
- [ ] macOS : la mission y est refusée tant que la preuve d'arrêt n'existe pas (AC-1.7). Le refus de `setsid` par le sandbox est-il la voie retenue ?
- [ ] La partie harness de cette spec est-elle recopiée dans `docs/agents/` du dépôt orcharness ?

## Écarts constatés le 2026-12-10 (orcharness 0.4.0)

Les critères ci-dessous sont laissés tels quels ; ce qui a changé et ce qu'il faudrait décider est dit ici.

- **Critère AC-5.1 (`harness_budget_set`).** Le critère parle du « champ partagé » de cette méthode, comme si la méthode existait encore. Elle est retirée en entier : elle figure dans la liste des méthodes retirées d'orcharness 0.4.0 (`rpc/src/methods.rs:355`), et l'était déjà à la 0.2.24. inser l'appelle toujours, depuis l'écran des budgets, avec `shared: true` (`crates/inser-agents/src/store/settings.rs:1099`). À décider : étendre le critère à tout appel de `harness_budget_set`, ce qui revient à masquer le réglage de budget tant que le harness ne l'annonce pas, ou garder le libellé actuel.
- **Critère AC-5.8 (refus affichés tels quels).** Depuis le 2026-12-09, les messages visibles du harness sont en anglais : un refus du harness affiché tel quel sera en anglais dans un écran en français. À décider : garder l'affichage brut, ou faire traduire par le client les refus attendus de la mission.
- **Critères AC-1.1 et AC-6.4 (référence à la 0.2.24).** Ces critères prennent pour référence le comportement de `plan_tasks` et le « plan manuel » de la 0.2.24. Entre la 0.2.24 et la 0.4.0, le code des plans, des travailleurs et des outils n'a changé que de noms (commits `000e6f53` et `7df60889`) : la référence vaut donc toujours. À décider : garder la version épinglée, ou écrire « la version courante sans la capacité `missions` ».
- **Décision liée à AC-1.8 (branche MCP).** La branche `worktree-agent-aa583d65aae588a57` n'existe plus ; le travail sur le MCP du harness a été intégré à `main` (outils MCP natifs, `mcpDisabled` sur `harness_start`). Un serveur stdio tourne toujours hors sandbox (`docs/agents/mcp-servers.md:7`), et la session d'un travailleur part aujourd'hui avec tous les serveurs déclarés (`kernel/host/src/workers.rs:125`, `mcp_disabled` vide). AC-1.8 reste donc nécessaire. À décider : qui prévenir à la place de cette branche, et si le mécanisme de `mcpDisabled` sert de base à l'interdiction.
