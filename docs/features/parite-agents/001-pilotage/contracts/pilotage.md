# Contrats · Piloter un tour et reprendre le fil

[Étude et références](../research.md) · [Données](../data-model.md) · [Règles communes](../../plan.md)

Les obligations décrites ici sont proposées pour Inser. Les appels existants sont identifiés par leur nom. Les autres opérations restent à concevoir.

- **K** — contrat déjà décrit par le Kernel, à négocier et à tester.
- **H** — garantie à valider ou à ajouter côté hôte.

<a id="us01"></a>

## [US01](../spec.md#us01) · Intention de guidage · K

Exiger `steerProtocol=1`, la méthode et la présence du moteur dans `steeringEngines`. `harness_steer` reçoit `taskId`, `expectedTurn` et `text` non blanc, sans caractère nul, de 1 à 16 384 octets UTF-8. Refuser une pièce jointe ou une commande de gestion et proposer la file.

**Résultat et reprise** — Seul `steered` atteste réception, sans garantir l’effet de la consigne. `busy` garde le texte, `unsupported` retire l’action, `unavailable` impose de relire le tour, `rejected` présente le refus. Pour `uncertain` ou une rupture, rapprocher journal et tentative, conserver « À vérifier » si la preuve manque. Aucun renvoi ni arrêt automatique. L’identifiant local ne devient pas un champ RPC.

[Tests de contrat](../quickstart.md#us01)

<a id="us02"></a>

## [US02](../spec.md#us02) · Proposition de plan · K

Exiger `planDecisionProtocol=1` et une proposition `plan.proposed` encore courante. `harness_plan_decide` reçoit `taskId`, `planId` et `decision`. `approve` impose `mode=auto` sans note. `keep_planning` omet le mode et admet une note facultative de 4 096 octets UTF-8 maximum sans caractère nul.

**Résultat et reprise** — Une réponse sans contenu atteste la prise en compte de la demande. Afficher l’exécution seulement sur événement du tour suivant. Sur plan remplacé ou résultat indéterminé, recharger proposition et mode, interdire un nouvel accord à l’aveugle. Diffuser l’invalidation à toutes les vues.

**Session fermée** — Avec `dormantDecisionProtocol=1`, la même décision est acceptée après une relance de l’app : l’hôte l’enregistre, rouvre la session comme elle était, puis lance le tour. Une décision enregistrée dont le tour manque se reprend une seule fois avec les mêmes boutons. Si la session ne se rouvre pas, l’hôte retire la décision et donne la raison ; le plan attend toujours. `harness_question_left` relit la question laissée par un arrêt, `harness_answer_question` avec `taskId` y répond. Aucune autorisation n’est accordée par une réouverture.

[Tests de contrat](../quickstart.md#us02)

<a id="us03"></a>

## [US03](../spec.md#us03) · Échantillon de contexte · K

Vérifier `compactionProtocol=1` et `harness_compact` sur une session ouverte au repos. Envoyer seulement `taskId`. Exclure simultanément départ depuis la file, édition d’historique et seconde réduction.

**Résultat et reprise** — Une réponse vide ne fournit aucun nombre de jetons. Réafficher l’état réel avec `harness_transcript` et les mesures de contexte. Calculer un écart seulement à moteur, nature et fenêtre comparables. Sur refus ou délai dépassé, préserver le brouillon et relire avant une nouvelle décision.

[Tests de contrat](../quickstart.md#us03)

<a id="us04"></a>

## [US04](../spec.md#us04) · Aperçu de relais · K+H

Sur `engineSwitchProtocol` compatible, le prochain `harness_send` porte le moteur et, le cas échéant, son compte conformément au client. Inclure la destination effective de la file dans l’aperçu. Le résumé édité d’un nouveau fil utilise le départ normal avec consentement.

**Résultat et reprise** — Vérifier `task.engine_changed` ou la session relue. Aucun statut actuel ne prouve la liste exacte des données internes du fournisseur. Pour la garantir, demander à l’hôte un manifeste borné et un identifiant à revalider à l’admission. À défaut, afficher « Mémoire du moteur inconnue » et limiter la promesse au contenu préparé.

**Capacité disponible (K, utilisée)** — Seuls ces éléments sont appelés ou lus :

- `harness_status.engineSwitchProtocol` ≥ 1, sinon aucun relais ni changement de moteur.
- `harness_status.idempotencyProtocol` ≥ 1 (Kernel 0.6.1 et 0.6.8), sinon aucune confirmation de relais dans le fil existant hors Bash : l’aperçu le dit et n’offre pas « Continuer sur … ».
- `harness_send` avec `engine` et, le cas échéant, `account`. Un relais confirmé passe par la vérification hôte du compte (`harness_relay`).
- La notice `task.engine_changed` (`from>to`, `moteur:compte`) et le journal du même type (`to`, `toInstance`, `toAccount`, `reverted`, `error`).
- `turn.failed` avec `refusal.kind = quota`, `limit` et `resetsAtMs`.
- `harness_start` pour un nouveau fil.

Aucun RPC n’est ajouté.

**Garantie côté Inser** — L’aperçu (`AgentsStore::relay_preview`) liste les éléments suivants :

- source, destination et compte masqué ;
- dossier et mode ;
- texte préparé par Inser (renvoi du message refusé ou demande de poursuite) et nombre de pièces jointes ;
- messages en attente, dans leur ordre, avec leur sort : en pause, vers la destination, déjà confirmés ou à revalider ;
- omissions et « Mémoire du moteur inconnue ».

Son empreinte couvre en plus la version du choix, la génération de connexion et le texte entier des messages. Elle change à toute modification du choix de moteur, de l’offre de quota ou de la file. `confirm_relay_preview` et `start_relay_thread` refusent une empreinte dépassée sans rien envoyer : l’écran doit être relu. Le moteur affiché ne change qu’à la notice ou au journal.

Un relais déjà confirmé (`confirmedTo`) ne part que vers sa destination. Tout autre destinataire suspend la file jusqu’à une nouvelle validation.

**Relais confirmé dans le fil existant ([US51](../../009-suite-int68/spec.md#us51), variante du 18 décembre)** — Après quota comme pour un moteur ou un compte choisi au compositeur :

- Un seul message explicite part : le message refusé, sinon la demande de poursuite « Continue là où tu t’es arrêté. », affichée d’avance dans l’aperçu manuel. La poursuite ne remplace le message refusé et ses pièces jointes que si le journal porte le `turn.finished` d’un tour de l’utilisateur postérieur au refus (son message au fil, ce même tour fini) ; une réduction du contexte, une relance automatique ou un tour sans fin réussie n’en sont pas. Sans cette preuve, le message refusé repart. Le mode montré est celui qui part : celui du message refusé, sinon celui choisi au compositeur, sinon celui de la session. Pour un changement manuel, si la destination ne l’offre pas, l’aperçu le dit lui-même, avec le contrôle du dépôt et son texte (« Le mode Auto est indisponible. Choisis un autre mode ou change de modèle. »), et grise « Continuer ». Un mode plus restreint (Plan) n’est jamais appliqué à sa place.
- Il entre en tête de la file avec sa destination persistée `confirmedTo` (moteur, compte affiché, libellé masqué comme dans l’aperçu), sous la clé d’idempotence de son message. Sa ligne de file dit « Vers … », une adresse masquée dans le texte et le nom accessible. Un ancien fichier de file sans `confirmedTo` se relit tel quel.
- Un seul relais à la fois, jamais réutilisé : tant qu’un relais confirmé est dans la file (en attente, refusé, absent, en vol ou incertain), aucun autre ne se confirme, ni par l’aperçu ni par « Continuer sur … ». L’aperçu le dit : refusé ou absent, l’envoyer depuis la file ou le reprendre par « Modifier », qui remet son texte et ses pièces jointes dans le brouillon ; incertain, le vérifier ou le retirer ; en vol, attendre.
- **Offre de quota.** Elle n’est consommée qu’au dépôt réussi du relais : une confirmation refusée (validation, changement de moteur, mode, écriture, relais déjà en file) la laisse proposée. Elle suit tous les messages partis pendant qu’elle est proposée, renvoi d’un ancien relais compris : elle tombe à la première admission ; tant qu’un d’eux attend son verdict (en vol, incertain), elle attend ; tous refusés, elle revient au dernier refus avec le suivi du tour refusé (message, pièces jointes), jamais bloquée une fois tous les verdicts connus.
- Le compte confirmé est vérifié directement, quel que soit le moteur (un second compte Codex connecté se confirme) ; la sélection automatique du relais de quota ne change pas. Au départ, un moteur rechoisi sans compte (`None`) ou `default` se résout au compte que montre le compositeur avant la comparaison avec `confirmedTo`. L’empreinte de l’aperçu couvre l’identifiant effectif du compte de chaque côté : deux comptes de même libellé ne se confondent pas.
- Le mode confirmé part toujours avec le relais (`permissionMode`), même égal au mode retenu pour la session : celui-ci est noté à l’admission, avant que le moteur ne l’applique.
- **Pause de la file.** Ouvrir l’aperçu manuel confirmable met la file de la session en pause et retire la priorité ordinaire déjà posée (Entrée retenue par une relecture de l’historique, « Envoyer maintenant » retenu par un arrêt en transit), y compris sur une file déjà en pause, dont la marque et la suspension restent : rien ne part seul avant la confirmation, et un message écrit pendant la pause (Entrée compris, session au repos ou non) attend derrière les autres, sans priorité. Seuls le relais confirmé et les gestes explicites du plateau passent. Le plateau dit « File en pause jusqu’à « Reprendre » », avec « Reprendre », y compris sur une file vide pendant un tour. Un arrêt, un échec avec son motif ou un message incertain gardent leur propre état, prioritaire. La pause est levée par « Reprendre », par « Annuler » de l’aperçu qui l’a posée (si aucune confirmation ne l’a remplacée depuis, ici ou dans une autre fenêtre), ou quand la file est vide et la session au repos. Si la vue disparaît autrement (volet, onglet, fenêtre, Inser fermés), la pause reste, visible. Changer d’onglet ou de volet ne ferme pas l’aperçu et garde le résumé modifié.
- Un tour qui finit en échec pendant la pause s’enregistre et se montre : « File suspendue après un échec », distinct de la pause. Le constat se fait à la fin effective du tour (changement d’état de la session), même si son message attend encore sa réponse d’admission ; une reprise des files (reconnexion, relecture) ne transforme pas en échec l’erreur déjà vue du tour de quota.
- À la confirmation, la pause demeure tant que d’autres messages attendent, dans leur ordre, et se lève au départ du relais s’il n’en reste aucun. Seul l’échec du tour de quota auquel le relais répond devient cette pause ; tout autre échec (panne, écriture refusée, arrêt sans réponse, échec antérieur au tour refusé) et un refus dont le motif est dit restent « échec ». Une confirmation refusée au changement de moteur ou au dépôt du relais (mode non offert, écriture) rétablit la marque de l’aperçu et la suspension d’avant : « Annuler » et « Reprendre » marchent encore.
- La pause est écrite dans `Holds` avec la suspension de la file : `{"relayPause": true}`, et `"hold"` s’il y en a une. Une version antérieure d’Inser (`1350968`) ne sait pas lire cet objet : elle tient l’entrée pour illisible et suspend la file (« échec »), rien ne part sans « Reprendre ». Une pause écrite sur une file vide se relit et tombe au repos de la session.
- Pendant un tour, l’aperçu dit que l’agent travaille, même frais, et se relit à chaque fin de tour : « Confirmer » devient possible sans rouvrir.
- Retirer le dernier message incertain relance la file : les messages ordinaires partent ou disent pourquoi ils attendent.
- Réponse perdue : la ligne n’offre que « Vérifier » et « Retirer ». Le store refuse aussi le renvoi jusqu’à une absence établie au journal ; une charge tronquée sans preuve positive garde l’incertitude. Chaque retour sur la session relance la vérification. Le motif d’un refus reste lisible, à part du diagnostic d’une vérification qui ne tranche pas.
- La provenance dans le fil est la notice `task.engine_changed` du harness. Sous Bash, seul le relais de quota se confirme ; un choix manuel y reste un envoi ordinaire et ne pose pas de pause. Le relais vers un nouveau fil n’est pas concerné.
- **Limites connues, non corrigées.**
  - Pendant un tour automatique, un guidage (`turn.steered`) inscrit aussi un message de l’utilisateur au fil. La preuve de réussite (`turn.finished` du même tour) ne vérifie pas l’origine de `turn.started` : un tel tour peut être pris pour un tour de l’utilisateur, et la poursuite remplacer à tort le message refusé. Fenêtre théorique.
  - Après une admission sans départ effectif du tour, l’écho ne restitue que le texte du message : ses pièces jointes ne reviennent pas au brouillon. Antérieur à US51.
  - Relue par `1350968`, l’entrée `{"relayPause": true, …}` suspend la file (« échec »), puis est réécrite `"failed"` : la pause neutre, une pause sur file vide et le diagnostic `check` des messages ne sont pas préservés.

Le nouveau fil reçoit uniquement le résumé relu, au plus 8 192 octets UTF-8 sans caractère nul. Il part par le départ normal, immédiatement ou pas du tout. La session d’origine, sa file et son moteur restent inchangés et la proposition de quota est retirée.

**Frontière T019 · manifeste de transfert (proposition H, non disponible)** — Rien de ce qui suit n’est annoncé par le Kernel ni appelé par Inser. Proposition à négocier avec l’hôte :

- `harness_handoff_manifest { taskId, engine, account? }` rendrait `{ manifestId, version, engine, account, expiresAtMs, items: [{ kind, digest, bytes }], omitted: [{ kind, reason }] }`. La liste serait bornée et décrirait ce que le moteur de destination recevra réellement de l’historique natif.
- `harness_send` accepterait `expectedManifest: { manifestId, version }`. L’hôte refuserait l’admission avec `manifest_stale` si le contenu a changé entre l’aperçu et l’admission. Aucun renvoi automatique : le client relit le manifeste et redemande l’accord.
- Annonce par une capacité dédiée, par exemple `handoffManifestProtocol=1`. Sans elle, Inser garde « Mémoire du moteur inconnue ».

La garantie de contexte exact ne sera publiée qu’après vérification sur un compte de test autorisé. Elle reste hors de la capacité disponible ci-dessus.

[Tests de contrat](../quickstart.md#us04)

<a id="us05"></a>

## [US05](../spec.md#us05) · Sommet de conversation · K+H

Sur `turnEditProtocol=1`, `harness_undo_turn` et `harness_redo_turn` prennent seulement `taskId` et renvoient `turn` et `prompt`. Vérifier d’abord la session au repos et l’effet réel sur les fichiers pour le moteur. En accès concurrent, exiger un contrôle du sommet côté hôte ou un écrivain exclusif.

**Résultat et reprise** — Relire le transcript et les points de sauvegarde après mutation. Le RPC ne porte ni tour attendu ni preuve de non-duplication à la demande du client. Sans exclusivité démontrée, bloquer l’édition en place. En cas d’écart ou de doute, suspendre toute autre édition et proposer la copie du texte.

[Tests de contrat](../quickstart.md#us05)

<a id="us06"></a>

## [US06](../spec.md#us06) · Variante de reprise · K+H

`harness_fork_task` peut désigner un point de fichiers. Vérifier séparément le préfixe de conversation et l’état de fichiers attendu. Pour le premier message utiliser la base. Pour les fichiers courants, exiger une copie isolée prouvée, y compris les éléments non suivis choisis.

**Résultat et reprise** — Une bifurcation de fichiers seule ne garantit pas la reprise exacte du fil. Demander cette capacité à l’hôte si elle manque. Interdire une série aveugle d’annulations ou une restauration destructive de la source. Une variante incomplète reste non démarrée et identifiable à la reprise.

[Tests de contrat](../quickstart.md#us06)
