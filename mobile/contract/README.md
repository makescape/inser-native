# Contrat mobile `inser.mobile/1`

[US45](../../docs/features/parite-agents/008-distance-partage/spec.md#us45) · [Contrat US45](../../docs/features/parite-agents/008-distance-partage/contracts/partage.md#us45) · [Recette MOB-01](../../.usecase/mobile.md) · DEV-INS-73

Contrat fonctionnel **proposé** entre un hôte Agents (le poste) et ses clients iPhone, iPad, téléphone et tablette Android. Le poste reste la source de vérité. Chaque appareil reçoit une projection limitée au périmètre qui lui est accordé. Aujourd’hui, **seul le double de test sert ce contrat**. Aucun hôte réel n’expose `inser.mobile/1`. Un hôte réel sert `inser.attach/1`, qui reprend ses objets : voir [Hôte réel](#hôte-réel).

## Contenu

| Fichier | Rôle | Consommateurs |
|---|---|---|
| `v1/contract.json` | Version, enveloppe, bornes, capacités, méthodes, codes d’erreur et conduite du client | Apple, Android, hôte |
| `v1/fixtures.json` | Données sources synthétiques de deux hôtes homonymes A et B, deux comptes, quatre appareils | Double de l’hôte |
| `v1/cases.json` | 16 cas, réponses attendues de l’hôte, étape par étape | Apple, Android, hôte |
| `attach/replies.json` | Réponses réelles d’un hôte `inser.attach/1` : demande avec et sans `denyOnly`, refus, issue incertaine, reçu d’un accord plus ancien. Écrites et contrôlées par `link::tests::vectors` | Apple, Android |
| `attach/calls.json` | Chaque appel d’un téléphone à un hôte réel et sa réponse : association, `hello`, sessions, instantané, page, demande, décision, message, reçu, retrait. Écrits et contrôlés de même | Apple, Android |
| `attach/code.json` | Un code `inser://pair/` complet et son contenu. Le secret est synthétique | Apple, Android |
| `v1/timeline.json` | Reprise du fil par curseur côté client : répétition, chevauchement, réponse tardive de A, trou, nouvelle époque | Apple, Android |

Le code Rust correspondant est dans `crates/inser-core/src/harness/mobile.rs` (types, projection pure, règles du client). Le double déterministe, compilé pour les tests seulement, est dans `crates/inser-core/src/harness/mobile/double.rs`.

## Identités

Toutes les identités sont opaques, synthétiques et lisibles (`[a-z0-9-]`). Aucune URL, aucun chemin et aucun secret ne figure dans les vecteurs.

| Identité | Champ | Unicité |
|---|---|---|
| Hôte | `host.id`, `hostId` | Globale. `host.label` peut être homonyme et ne sert qu’à l’affichage. |
| Compte | `account` | Globale. Un appareil n’est reconnu qu’avec le compte de son association. |
| Appareil | `device` | Globale. |
| Projet, session, demande | `projectId`, `sessionId`, `requestId` | **Par hôte seulement.** A et B utilisent volontairement `proj-1`, `ses-1` et `req-1`. Le client indexe toujours par `(hostId, …)`. |
| Tour | `turn` | Par session. |
| Révision | `revision` | Par demande. Toute modification de la demande sur le poste l’incrémente. |
| Version d’association | `grantVersion` | Par appareil et par hôte. |
| Curseur | `cursor = { epoch, seq }` | Par session. Un changement d’`epoch` invalide tous les curseurs. |
| Clé d’idempotence | `key` | Choisie par l’appareil, par appareil. |
| Alerte | `alert` | Opaque, par appareil. |

## Enveloppe et versions

Chaque appel porte la version du client (`inser.mobile/1`) hors des paramètres. Chaque réponse est `{ "contract", "ok" }` ou `{ "contract", "error": { "code", … } }`.

- **Compatibilité** — L’hôte ne sert que les versions qu’il annonce dans `supported`. Une autre version, une version absente ou une méthode inconnue reçoit `contract_incompatible` avant toute lecture ou écriture. Au sein de `1`, l’hôte peut seulement ajouter des champs facultatifs. Un client ignore les champs qu’il ne connaît pas, sauf dans une alerte. Retirer un champ, changer un sens ou une borne impose `inser.mobile/2` et un nouveau dossier `v2/`. `v1/` n’est jamais réécrit.
- **Réponse d’une autre version** — Le client la traite comme incompatible. Il ne l’interprète jamais comme un succès.

## Méthodes et capacités

| Méthode | Capacité effective | Effet |
|---|---|---|
| `mobile_hello` | aucune | Identité de l’hôte, appareil, compte, version d’association, projets, `offered`, `capabilities`, échéance et bornes |
| `mobile_sessions` | `sessions.read` | Sessions des projets accordés, avec le nombre de demandes ouvertes |
| `mobile_snapshot` | `thread.read` | Instantané borné : curseur, derniers événements, `complete`, demandes ouvertes |
| `mobile_events` | `thread.read` | Page après un curseur, `limit` obligatoire et ramené entre 1 et 50 |
| `mobile_request` | `diff.read` | Contexte complet d’une demande et aperçu de diff borné |
| `mobile_alert_open` | `sessions.read` | Référence `{ hostId, sessionId, requestId }` d’une alerte, sans aucune action |
| `mobile_decide` | `decision.once` | **Seule écriture.** Réponse ponctuelle liée à la révision relue |
| `mobile_receipt` | `decision.once` | Relecture du reçu d’une clé après perte de réponse |

`offered` décrit ce que l’hôte sait servir. `capabilities` décrit ce que l’appareil peut faire, c’est-à-dire l’intersection de `offered` et des droits accordés. Le schéma mobile local proposé ici (quatre capacités) n’est donc jamais une promesse. Le client affiche et propose uniquement les actions de `capabilities`. Dans les jeux, A n’offre que la lecture et B offre tout. Le téléphone a tous les droits sur B, la tablette n’a pas la décision.

## Bornes

| Borne | Valeur | Dépassement |
|---|---|---|
| `eventsPerPage` | 50 | `limit` ramené à 50, renvoyé dans la page |
| `snapshotEvents` | 50 | Derniers événements seulement, `complete: false` |
| `diffLines` | 200 | `diff.truncated: true`, `totalLines` exact |
| `diffBytes` | 16 384 | Coupure sur une frontière de caractère, `truncated: true` |

## Accès

- Hors périmètre et inexistant reçoivent tous deux `not_found`. L’existence d’un projet, d’une session, d’une demande ou d’une alerte d’un autre appareil n’est jamais révélée.
- Un appareil révoqué reçoit `revoked` sur toute méthode, y compris `mobile_hello`, sans autre donnée. Le client purge alors ses caches privés. Une copie déjà hors ligne n’est pas effaçable à distance.
- Une association expirée reçoit `grant_expired`. Un appareil présenté avec un autre compte reçoit `not_paired`.
- L’authentification et l’association relèvent de US44 et MOB-02. Ce contrat ne les simule pas en production.

## Décision et reçu

1. Relire la demande (`mobile_request`) et afficher hôte, projet, session, tour, effet, révision et diff.
2. Envoyer `mobile_decide { requestId, revision, decision: allow|deny, scope: "once", key }`. v1 refuse `turn` et `task`.
3. L’hôte contrôle dans l’ordre : version, association, capacité, paramètres, clé déjà connue, périmètre, demande résolue, échéance, révision, diff complet si la demande est sensible.
4. La même clé avec les mêmes paramètres rend **le même reçu sans nouvelle écriture**. La même clé avec d’autres paramètres rend `key_conflict`.
5. **Résultat inconnu.** Une réponse perdue, illisible, d’une autre version, d’issue inconnue ou portant un code inconnu place la décision en état incertain. Le client lit alors `mobile_receipt { key }` avant toute autre décision. Le client vérifie l’hôte, l’appareil, la session, la demande, la clé, la révision, la décision et la portée du reçu. Une discordance laisse la décision en attente de rapprochement. Un reçu `applied` clôt l’action. `receipt_unknown` signifie que l’hôte n’a rien admis et n’acceptera plus cette clé, même si la première demande arrive en retard : relire la demande puis, seulement si elle est encore ouverte, décider à nouveau **sous une autre clé**. Aucun renvoi à l’aveugle.
   Tant que l’issue n’est pas connue, l’hôte répond `unknown` : la décision reste incertaine. Ne jamais l’afficher comme « non prise ».
6. **Refus seulement.** Une demande qui porte `denyOnly: true` ne s’approuve que sur le poste : elle engage un dossier, un projet ou un secret de cet ordinateur. Le client propose « Refuser » et dit où approuver. Champ facultatif, absent quand les deux réponses sont possibles. Un accord envoyé quand même est refusé.
7. Hors connexion, aucune décision ni aucun message n’est mis en file. Le texte reste un brouillon local, qualifié par compte, appareil, hôte, projet et session (MOB-06).

## Reprise du fil

Une enveloppe ambiguë (résultat et erreur ensemble), une capacité absente de l’offre ou une association arrivée à échéance ne permettent aucune nouvelle décision. Une page dont le décompte, la borne, le curseur final ou le recouvrement contredit l’état connu impose de reprendre un instantané. Un instantané plus ancien de la même époque ne peut pas faire reculer le fil.

Le client suit un seul `(hostId, sessionId)`. Une page ou un instantané d’un autre hôte ou d’une autre session est ignoré. C’est le cas d’une réponse tardive de A pendant la lecture de B. Les événements dont `seq` est inférieur ou égal au curseur sont dédupliqués. Un `seq` manquant, un `after` au-delà du curseur ou une autre `epoch` imposent un nouvel instantané sans modifier l’état local. L’hôte renvoie `cursor_gap` pour une autre époque, un curseur futur ou un début de journal purgé. Les demandes actives sont indexées par `requestId` et `request.opened`, `request.revised`, `request.resolved` ou `request.expired` les mettent à jour. Chaque demande n’apparaît donc qu’une fois.

## Alerte

La charge utile d’une notification est exactement `{ "contract": "inser.mobile/1", "alert": "<opaque>" }`. Tout autre champ fait rejeter l’alerte par le client. À l’ouverture, le client appelle `mobile_alert_open`, puis relit la demande. Une alerte ancienne ou dupliquée montre l’état courant (`expired`, `resolved`) et n’exécute rien.

## Hôte réel

`inser.attach/1` est servi par la fenêtre d’Inser. Son détail est dans [rattachement-agents.md](../../docs/rattachement-agents.md#iphone-simulé). En développement seulement, un iPhone simulé sur le même Mac le joint par un port de `127.0.0.1`. Aucun vrai téléphone ne le peut encore.

- **Liaison.** L’application n’écrit ni chiffrement ni trame : elle appelle la bibliothèque `crates/inser-attach`, décrite par `include/inser_attach.h` et construite par `sh tools/attach.sh`.
- **Issues.** `done`, `refused`, `not_sent` (aucun octet de la demande n’est parti), `maybe_sent` (seul un reçu dira la suite), `invalid`. Une réponse illisible ou tardive est toujours `maybe_sent`.
- **Heure de l’hôte.** `hello` rend `nowMs`, facultatif. Les échéances sont celles de l’hôte : le client les compare à cette heure, jamais à la sienne seule.
- **Envoyer un message.** `turn.send` s’ajoute aux quatre capacités de `inser.mobile/1` si le propriétaire le choisit. Le message est lié au dernier tour lu : si le fil a bougé, l’hôte répond `turn_changed` et rien ne part. `session.create` reste refusé à un téléphone.
- **Portée d’une réponse.** Un accord vaut une fois : l’hôte le force, quelles que soient les options offertes sur le Mac. Pour `net.connect` (Kernel), c’est la cellule ou la commande qui a demandé. Un **refus** de connexion ou de Docker vaut jusqu’à la fin du tour.
- **Effets.** `effect` est le nom que le harness donne à la demande : `fs.write`, `run_code`, `net.connect`, `command.once`, `command.docker`, `secret.call`, `mcp.*`, `web.*`, `delegate`, `spawn_task`, `plan_tasks`, `rlm.job_start`, `project` (Kernel) ; `fs.write`, `bash.https`, `bash.docker`, `bash.command`, `bash.mcp`, `bash.mcp.start` (Bash). La liste s’allongera : un nom inconnu s’affiche tel quel.
- **Ordre et textes.** Les sessions arrivent de la plus récente activité à la plus ancienne. Le résumé suit la langue de l’hôte et l’en-tête d’un diff nomme son fichier.
- **Reçu oublié.** Un hôte garde 1 024 reçus. S’il en a oublié un d’un appareil, il répond `unknown` à toute clé jamais vue de cet appareil, jusqu’à 30 jours après l’action oubliée. Un client ne conclut donc rien de `receipt_unknown` pour un envoi plus ancien.
- **Un suivi par appareil.** Le nouveau remplace l’ancien, qui finit en `gone` / `lost`.
- **Secrets.** L’hôte remplace par `[secret]` ce qu’il reconnaît comme un secret, dans les titres, les messages, les plans et les demandes. Une demande où une valeur manque porte `denyOnly: true`. Un secret reconnu après coup change l’époque du fil : le client relit un instantané et **remplace** ce qu’il gardait, sans fusionner.
- **Remonter le fil.** Un instantané s’arrête aux 50 derniers évènements. Pour lire ceux d’avant, appeler `events` avec `after = { epoch, seq: max(0, premier - 51) }` et `limit = min(50, premier - 1)`, où `premier` est le plus petit `seq` connu. `seq` 1 est le début du fil. Cette page se place devant : elle ne passe pas par la règle de suivi et ne touche pas au curseur courant. `cursor_gap` : relire un instantané. Même époque, l’hôte ne garde plus le début (2 000 évènements par fil) ; autre époque, repartir de l’instantané.
- **Époque.** Elle change à chaque démarrage de l’hôte. Un client qui garde une copie la remplace alors au premier contact.
- **Nom de l’appareil.** `inser_attach_watch` accepte `name`, facultatif : 1 à 40 **scalaires Unicode** (`unicodeScalars` en Swift, `chars` en Rust), sans espace au bord, ni caractère de contrôle, ni marque de sens d’écriture (U+061C, U+200E, U+200F, U+2028 à U+202E, U+2066 à U+2069). Un nom qui ne convient pas est ignoré, sans refuser le suivi. Sans nom, l’hôte garde le précédent. Il l’affiche avec l’identifiant court, n’en déduit aucun droit et l’efface au retrait.
- **App gelée.** La bibliothèque répond seule à chaque signe de l’hôte. Sans réponse pendant 15 secondes, l’hôte finit le suivi et n’affiche plus l’appareil comme connecté. Au réveil, le suivi finit en `gone` / `lost` : le rouvrir.
- **Harness qui démarre.** Une lecture peut porter `unserved` (`not_ready`, `unsupported`). Ce n’est pas une perte de droits : garder l’association et relire.

## Codes d’erreur

| Code | Conduite | Sens |
|---|---|---|
| `contract_incompatible` | `degrade` | Version ou méthode non servie. `supported` liste les versions acceptées. |
| `capability_missing` | `degrade` | `capability` n’est pas effective pour cet appareil sur cet hôte. |
| `not_paired` | `pair` | Appareil inconnu ou présenté avec un autre compte. |
| `revoked` | `purge` | Association retirée. Purger, ne plus lire. |
| `grant_expired` | `pair` | Association échue. |
| `not_found` | `reread` | Inexistant ou hors périmètre, indistinctement. |
| `request_expired` | `reread` | Échéance dépassée. Aucun accord possible. |
| `request_resolved` | `reread` | Déjà tranchée, sur le poste (`by: host`) ou un appareil (`by: device`). La `resolution` est jointe. |
| `revision_changed` | `reread` | La demande a changé. `revision` donne la révision courante. |
| `diff_incomplete` | `reread` | Demande sensible et diff tronqué. Confirmer est interdit. |
| `cursor_gap` | `snapshot` | Relire un instantané. |
| `key_conflict` | `reread` | Clé déjà utilisée pour une autre décision. |
| `receipt_unknown` | `reread` | Aucune décision admise sous cette clé, qui ne sert plus. |
| `invalid_params` | `degrade` | Paramètre absent ou hors contrat, par exemple `scope: "task"`. |
| tout autre code | `receipt` | Résultat inconnu. Lire le reçu avant toute autre décision. |

## Divergences avec le contrat réel du dépôt

À traiter avec US36, US44, DEV-INS-60 et DEV-INS-68 **avant** d’activer une action réelle.

| Sujet | Contrat réel actuel | `inser.mobile/1` |
|---|---|---|
| Méthodes | Aucune méthode `mobile_*`. `harness_methods` (`crates/inser-agents/src/harness/client.rs`) n’en liste aucune. | Huit méthodes proposées, toutes servies par le double seulement |
| Hôte | Une connexion locale par daemon (`HarnessState`, `harness_call`). Aucune identité d’hôte dans les réponses. | L’hôte est identifié dans les projections et les reçus. Le client conserve la provenance des erreurs. Clés qualifiées par hôte. |
| Appareil, compte, droits | Absents. `harness_subscribe` livre tout le snapshot `{ tasks, cards, questions }` au dernier abonné. | Projection par association, `not_found` hors périmètre |
| Décision | `harness_answer { cardId, decision: allow\|deny, scope: once\|turn\|task }` (`AnswerCall`, `contract.rs`) sans révision attendue ni clé d’idempotence | `revision` obligatoire, `scope` limité à `once`, `key` et reçu |
| Révision | Absente. Pour `fs.write` seulement, `daemon/write_checks.rs` compare les métadonnées du fichier avant `harness_answer`. | `revision` par demande, `revision_changed` |
| Reçu | Aucun. Seule l’update `cardClosed` suit une réponse, sans relecture possible après perte. | `mobile_receipt` |
| Échéance | Pas d’échéance sur `Card` | `expiresAtMs`, `request_expired` |
| Journal | `harness_journal { limit, kind(s), taskId, beforeSeq }` lit à rebours. `Update::Entries { seq }` pousse en direct. Aucune époque. Bash n’attribue pas de `seq` en direct (`TranscriptDirty`). | Lecture en avant après `{ epoch, seq }`, `cursor_gap`, instantané borné |
| Diff | `CardWriteDiff::Text { diff, truncated }` côté carte, `harness_changes` par tâche | `diff.lines` borné en lignes et octets, `diff_incomplete` pour une demande sensible |
| Alerte | Aucune remise par appareil | Charge opaque, `mobile_alert_open` |
| Version | `harness_status.rpcProtocol` (4) pour le daemon | `inser.mobile/<n>` indépendant du protocole du daemon |

## Procédure indépendante pour Apple et Android

Les deux clients utilisent les mêmes fichiers, sans dépendance ni réseau.

1. Copier ou référencer `mobile/contract/v1/` tel quel dans les ressources de test. Vérifier que chaque fichier porte `"contract": "inser.mobile/1"`.
2. Décoder `contract.json`. Les capacités, méthodes, bornes et codes doivent correspondre aux types du client. Un code inconnu doit se lire comme résultat inconnu (`receipt`).
3. Pour chaque étape de `cases.json`, décoder `expect` avec les types du client, puis réencoder. Les champs présents dans `expect` doivent être conservés à l’identique. Les tableaux sont complets. `lose: true` signale une réponse perdue, sans attendu : le client doit passer en état incertain puis lire le reçu. `writes` donne le nombre cumulé de décisions admises sur cet hôte.
4. Rejouer `timeline.json` sur le suivi de fil du client en partant d’un état vide. Après chaque étape, comparer `outcome`, `cursor`, la liste des `seq` et les demandes actives.
5. Vérifier qu’aucun écran ne mélange `témoin-A : pomme` (hôte A) et `témoin-B : cerise` (hôte B), et que `réservé`, `proj-2`, `ses-9` et `req-9` n’apparaissent jamais.

Côté hôte, depuis la racine du dépôt :

```sh
cargo test --locked --offline -p inser-core --lib harness::mobile::
```

Ce test rejoue tous les cas sur le double, vérifie l’instantané de `timeline.json` contre l’hôte B simulé et contrôle que `contract.json` correspond au code Rust. Un succès sur le double ne remplace pas la vérification du contrat réel.

## Contraintes des tickets suivants

MOB-02 à MOB-10 conservent ces identités, le curseur, les périmètres, l’échéance, la décision ponctuelle idempotente avec relecture du reçu, l’aperçu de diff borné, l’alerte opaque, l’absence de commande différée et le brouillon hors ligne. Toute rupture passe par `v2/`.

## Autorisation de l’hôte

Le [rattachement du poste](../../docs/rattachement-agents.md) distingue l’appareil, son compte, son client, la génération du propriétaire, le profil et la version de son autorisation. `Grant::mobile_access` projette uniquement les capacités communes à `inser.attach/1` et à `inser.mobile/1`. La possibilité d’envoyer depuis un autre poste ne donne aucun droit d’écriture à un mobile. Ces contrats restent servis sur doubles locaux.
