# Vérifier le contrat RPC d’Orcharness

Depuis la racine d’Inser, la commande suivante lance les mêmes tests que la CI Linux.
Elle utilise le transport simulé et ne démarre aucun daemon.

```sh
sh tools/orcharness-contract.sh --check
```

Le test Rust `cargo test --locked -p inser-agents --lib harness::drift_tests::` vérifie
toujours [l’extrait local](../crates/inser-agents/src/harness/drift_tests/orcharness.json).
S’il manque ou ne se lit plus, le contrôle échoue. Il compare les noms transmis par
`client.rs`, ses modules MCP, `release.rs`, `turn_history.rs`, `thread/agents/stop.rs`,
`inser-core/src/harness/mod.rs` et les règles programmées (`schedule/upstream.rs`,
`schedule/follow.rs`), ainsi que le client distant (`inser-core/src/harness/ssh.rs`), au contrat RPC 4. Le numéro de protocole seul ne garantit pas la présence des méthodes. Par exemple,
le contrat 0.6.1 n’offre ni `harness_mcp_gateway` ni `harness_engine_account_home`.

Les alias des réglages sont contrôlés sous leurs noms transmis. Les deux commandes
`harness_mcp_serve` et `harness_mcp_reply` appartiennent à Bash. `BASH_ANNOUNCED` nomme
les méthodes que Bash sert depuis peu, `harness_steer` et `harness_interrupt_agent`. Le
contrôle vérifie qu’il les sert encore, mais Inser ne les offre sous Bash que si son statut
annonce `steerProtocol` ou `agentInterruptProtocol`, chacune pour sa seule méthode. Les exceptions des anciens
protocoles et les commandes locales restent explicites dans
[drift_tests.rs](../crates/inser-agents/src/harness/drift_tests.rs).

La colonne `works` du Kernel désigne les méthodes susceptibles de démarrer ou modifier
un travail pendant un arrêt. Un client en lecture seule ne doit y avoir accès dans
aucun cas. Le service Inser réserve aussi certaines commandes classées `reads` au client
écrivain. Le test confronte cette liste bornée à `service::is_mutation`. Pour les objets
énumérés dans `TYPES`, il vérifie les noms de champs, leur présence obligatoire ou
facultative et les valeurs nulles possibles. Il contrôle aussi la lecture des réponses
d’usage RPC 4 antérieures à `costEstimated`.

## Identité de l’hôte dans les sorties d’outils

Les nouveaux processus Kernel et Bash lancés par Inser reçoivent par défaut
`ORCHARNESS_MASK_HOST=1`. Le choix explicite `0` sur l’hôte de lancement désactive ce
masquage. Cette option de processus ne modifie aucun fichier du profil. Studio utilise
« Cet ordinateur » quand le masquage est actif, sans lire le nom du poste.

Dans **Réglages › Application**, le paquet actif et le fil SSH présentent chacun
l’indication reçue de leur propre processus. `harness_status.hostIdentityMasked`
est un booléen facultatif. Seul un hôte prêt en RPC 4 peut confirmer son état.
Une valeur absente ou invalide laisse l’état inconnu. Lors d’une reprise SSH,
si la réponse diffère, déconnecter et reconnecter explicitement pour la relire.
Le client ne transmet aucun nom ni aucune valeur locale de masquage dans cette option.
Il applique le choix du serveur au lancement d’un nouveau service. Un service déjà
en cours conserve son environnement jusqu’à son prochain démarrage.

Il s’agit des valeurs connues du processus, notamment le dossier personnel, les
identifiants de connexion et les noms et courriels Git présents dans l’environnement.
Le remplacement littéral peut aussi masquer une partie d’un mot, surtout avec un
identifiant très court. Sous Kernel, la détection peut entraîner une demande
d’autorisation supplémentaire. Les noms inconnus, les transformations arbitraires,
les messages et les pièces jointes nécessitent un contrôle distinct. Les anciens
journaux ne sont pas modifiés.

## Droits par dossier d’une session

`extraDirectoriesProtocol` à 1 autorise des dossiers supplémentaires, `rootAttributionProtocol` à 1 garde leurs droits séparés. Inser exige les deux et envoie toujours `rootAttribution: 1` avec `extraDirectories`. Sans la seconde annonce, le Kernel ouvrirait ces dossiers en écriture sans carte. Aucun départ n’a donc lieu. La réponse de `harness_start` porte `roots`, comparé à la liste demandée.

`Card.root` nomme le dossier où une demande écrit. `harness_answer` avec `allow` répète son identité dans `rootId`. `harness_changes.roots` contient ce que l’hôte a écrit dans chaque dossier. `harness_root_restore` l’annule avec `expectedSeq` et une clé. `observed` liste ce qui a bougé dans un dossier pendant un appel MCP, sans désigner d’auteur. Kernel et Bash servent ce contrat. Bash refuse `extraDirectories` sans `rootAttribution`. Détails dans [Racines d’une session](racines-session.md).

## Reprise d’une conversation importée

`nativeImportProtocol` à 1 et `nativeImportProviders` disent quels fournisseurs l’hôte sait poursuivre. `harness_native_import_check` lit la conversation par son identifiant, compare l’empreinte, le dossier et le compte, sans tour ni écriture. `harness_start` la poursuit avec `nativeImport`, une clé et le lien de compte rendu par la vérification. Un refus structuré ne démarre rien et garde le brouillon. Une conversation n’est poursuivie que par une session à la fois.

Kernel et Bash poursuivent Claude Code et Codex. Un hôte plus ancien peut refuser Codex sous Kernel avec `engine_unsupported`. Codex reçoit les éléments de la copie dans un fil neuf, avec les outils de l’hôte. Un élément qu’il perdrait donne `source_unreadable`. Sous Kernel, chaque nouveau fil repart de cette copie, y compris après une relance. Si la conversation dépasse le contexte du modèle, le message ne part pas et l’erreur donne les deux tailles.

## Suivi du départ d’une règle

Le [service de planification de Kernel](regles-programmees.md#durée-maximale) attend trois annonces à la version 1. `startAdmissionProtocol` permet d’envoyer une clé unique et de relire son reçu. `scheduledTurnProtocol` distingue le premier message d’une commande ultérieure dans la même session, même après un départ sans tour. `stopTurnProtocol` permet de conditionner l’arrêt à la création de la session et au tour observé. Un hôte plus ancien reste utilisable pour ses autres fonctions.

Si le Kernel annonce aussi `scheduledTimeLimitProtocol` à 1, le service ajoute à `harness_stop_turn` un seul objet `scheduledTimeLimit` contenant la clé `idempotencyKey` du départ. Le Kernel vérifie son reçu sans écrire la clé dans le journal. Ce motif est réservé au premier message de cette création et ne peut pas interrompre un message ultérieur. Une clé différente, une nouvelle ouverture de session ou un premier départ sans tour ne suffisent jamais. Les cinq champs de ciblage restent obligatoires. Le service mesure la durée. Le Kernel contrôle l’identité du travail visé et conserve le premier motif d’arrêt reçu.

Sur un serveur sans cette annonce, le service conserve les cinq champs de la demande existante. Il ne réessaie jamais une demande refusée en retirant l’identité du tour. Les arrêts manuels et les clients SSH continuent d’utiliser la forme initiale.

Les événements `session.start_admitted` et `session.start_no_turn` ne contiennent ni texte de la demande ni clé. Pour une session isolée par Kernel, l’arrêt conditionnel sur une copie exige le premier tour du départ par clé sans sous-agent. L’arrêt du fil SSH reste limité aux sessions sur place. Un refus ou une réponse perdue ne déclenche jamais un arrêt global.

## Reprendre un fil SSH après arrêt du serveur

`sendAdmissionProtocol` à 1 autorise l’envoi d’un message depuis une [copie associée](rattachement-agents.md#message). `expectedTurn` accompagne alors la clé de `harness_send` et de `harness_resume` : le daemon refuse le message si le fil a un autre dernier tour. `harness_send_admission` dit ensuite si la session a pris cette clé, sans rien envoyer. Une session inconnue répond une erreur, qui ne prouve rien.

Pour proposer « Reprendre et envoyer », Inser vérifie que le serveur déclare `resumeAfterTurnProtocol` à 1 et que la dernière exécution du fil est terminée. Une absence dans l’instantané Kernel ne prouve ni la suppression du fil ni le droit d’y écrire. La liste persistante doit confirmer un seul fil non archivé du même projet et de la même génération. Sous Bash, le fil doit être présent et fermé. L’événement de fin doit référencer la séquence réelle de son départ.

Sous Kernel, une fin réussie est admissible. Après une interruption explicite, le journal doit contenir un unique `turn.failed` du tour avec `reason` égal à `interrupted`. L’admission du premier départ ou la distribution liée à la dernière demande doit précéder `turn.prompt_accepted`. Un simple `turn.interrupted` écrit pendant une réparation ne suffit pas. Le serveur vérifie aussi qu’aucune exécution d’outil ne reste ouverte. Sous Bash, une fin dépourvue de `startedSeq` ne permet pas de reprendre le fil.

Le panneau traite les commandes `/goal` à part. Il explique leur indisponibilité, garde le texte modifiable et désactive l’envoi. La méthode de reprise rejette également ces commandes, qui pourraient agir sur un objectif sans ouvrir le tour attendu. La mention de `/goal` dans une phrase reste possible.

La reconnexion ne relance rien. Au clic, le client recontrôle la cible, la configuration du compte, le mode Auto, le dernier tour et la tête du journal. Il enregistre la demande en attente sur disque avant de transmettre `harness_resume_after_turn`. Le serveur demande sa propre preuve avant admission. La requête associe les cinq champs de ciblage du tour à `expectedLastSeq`, au projet, au moteur et à une clé d’admission. L’historique Bash peut aussi exiger `expectedConversationRevision`. Une nouvelle carte, une autre admission, un changement de droits ou un écart de séquence empêchent la reprise.

Le texte du brouillon disparaît seulement quand le journal relie un nouveau départ à cette demande. Après une coupure, la relecture permet de retrouver son résultat. Une demande incertaine n’est jamais renvoyée automatiquement. Un serveur sans cette capacité conserve la lecture du fil fermé et la possibilité d’en ouvrir un neuf. Ce parcours porte sur une session sur place avec l’instance par défaut. Les informations de compte rendues par le moteur ne permettent pas toujours d’identifier la personne connectée au fournisseur.

## Comparer avec les sources puis actualiser l’extrait

Lorsqu’il existe, le dépôt voisin `../orcharness` ou, à défaut, `../termorcharness`
est comparé à l’extrait. Un chemin explicite est prioritaire, dans l’ordre
`ORCHARNESS_DIR`, puis `TERMORCHARNESS_DIR`. Tout dépôt sélectionné doit être complet.

```sh
export ORCHARNESS_DIR="$(cd ../orcharness && pwd)"
sh tools/orcharness-contract.sh --check
```

Le contrôle confronte l’union `HarnessMethod` générée dans
`packages/harness-client/src/contract.ts` à la table `METHODS` de `rpc/src/methods.rs`.
Il vérifie aussi le dispatch de `bash/src/daemon.rs` et l’égalité octet par octet de
`crates/inser-core/src/openai-prices.json` avec la source d’Orcharness
`kernel/core/src/harness/budget/openai-prices.json`.

Après examen du changement, adapter les appels et les types concernés. Si les tarifs
ont changé, recopier la grille canonique avant la synchronisation. Cette commande
contrôle les sources, remplace l’extrait local et la table de cas des règles d’organisation
(`crates/inser-core/src/policy/cases.json`, copiée de `rpc/policy/cases.json`), puis rejoue
les tests des deux.

```sh
sh tools/orcharness-contract.sh --sync
git diff -- crates/inser-agents/src/harness/drift_tests/orcharness.json
```

L’extrait est une sélection et une reformulation des déclarations d’[Orcharness](https://github.com/makescape/orcharness),
Copyright 2026 Makescape, sous [licence Apache 2.0](../assets/licenses/LICENSE-APACHE).
Il sert aux tests. L’archive du Kernel téléchargée par l’application conserve sa propre
épingle et ses contrôles d’intégrité.
