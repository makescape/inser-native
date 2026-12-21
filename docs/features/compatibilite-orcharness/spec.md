# Compatibilité RPC 4 entre Bash et Kernel

Propositions pour le dépôt orcharness, relevées le 12 décembre 2026.

**Suivi avec Bash 0.1.6.** La révision `e9d15d95` a été compilée et testée sous Linux dans un répertoire temporaire, indépendamment du checkout en cours de modification. Le journal du daemon (archive Orcharness `e9d15d95:bash/src/daemon.rs#L1183-L1204`) expose la dernière requête du modèle (archive Orcharness `e9d15d95:docs/agents/context-usage.md`) séparément du budget cumulé. Inser lit ces entrées même en l’absence d’horodatage. En fenêtre détachée comme dans le fil principal, les moteurs de test Claude (258 sur 4 096) et Grok (7 038 sur 256 000, capacité estimée) donnent respectivement 6 % et environ 3 %. Une limite inconnue laisse uniquement le nombre de jetons. Les six propositions ci-dessous documentent les écarts relevés sur la version précédente.

**Observé dans Inser.** Le daemon Linux `orcharness-bash 0.1.5` a été interrogé via un relais de test, avec un moteur simulé et des données isolées. Le paquet Kernel v0.4.7 pour Mac Apple Silicon (archive Orcharness `v0.4.7`) a répondu en RPC 4 sur ses flux standard. Ces deux serveurs n’offrent pas les mêmes fonctions.

**Sources.** À la révision `ecd63723`, le workspace Rust est en 0.5.0 et Bash en 0.1.5 (archive Orcharness `v0.4.7:bash/Cargo.toml#L1-L5`). Les liens vers le code utilisent le tag public `v0.4.7` (`c0ef1061`). Cette commande vérifie dans orcharness que les quatre fichiers Bash cités sont identiques.

```sh
git diff --exit-code v0.4.7 ecd63723 -- bash/Cargo.toml bash/src/daemon.rs bash/src/changes.rs bash/tests/daemon.rs
```

Les critères sont des tests à ajouter. Priorité à la découverte des capacités, à l’absence de double envoi et aux autorisations ponctuelles.

<a name="us-1-decouverte"></a>

## US-1 Découverte

Je veux voir uniquement les actions disponibles sur l’hôte connecté.

**Code.** Bash (archive Orcharness `v0.4.7:bash/src/daemon.rs#L488-L518`) s’identifie dans `harness_status.version`, sans `server_methods`. Son `harness_mcp_servers` renvoie `[]`, incompatible avec l’objet attendu (archive Orcharness `v0.4.7:kernel/core/src/harness/mcp_servers/view.rs#L143-L157`).

**Critères.** Publier un identifiant stable dans le statut et la table `name`, `startsWork` (archive Orcharness `v0.4.7:rpc/src/methods.rs#L240-L250`) pour les méthodes conformes. Enchaîner Kernel → Bash → Kernel. Sous Bash, vérifier `rpcProtocol=4`, `workersProtocol=0` et aucun appel de fond aux pages MCP, comptes, objectifs ou travailleurs. Sans Bubblewrap, vérifier `available=false`, un `sandboxReason` explicite et un fil toujours lisible.

## US-2 Formats

Je veux retrouver le moteur et chaque message une seule fois après reconnexion.

**Observé.** Le décodage initial signalait `missing field 'providerName'` sur `harness_engines` puis `missing field 'seq'` sur `harness_transcript`. Un `tool_use` Bash est suivi d’un `tool_result` de rôle `user`.

**Code.** Bash annonce le tour avant de répondre par `{taskId}` (archive Orcharness `v0.4.7:bash/src/daemon.rs#L740-L773`). Les événements en direct (archive Orcharness `v0.4.7:bash/src/daemon.rs#L793-L813`) n’ont pas de séquence.

**Critères.** Démarrer, envoyer, fermer, reprendre et relire après redémarrage. Décoder les moteurs (archive Orcharness `v0.4.7:kernel/host/src/engines.rs#L491-L505`), les entrées (archive Orcharness `v0.4.7:kernel/store/src/transcript/model.rs#L103-L115`) et un `TaskView` (archive Orcharness `v0.4.7:rpc/src/session.rs#L374-L397`) pour `harness_start` et `harness_resume`. Conserver `taskId`, `toolUseId`, `seq` et `tsMs` entre flux et relecture. Ne jamais attribuer l’isolation Kernel à Bash. Un accusé tardif ne remplace pas un état `idle` déjà reçu.

## US-3 Envoi

Je veux savoir si mon message est parti après une coupure, sans refaire exécuter ma demande.

**Code.** Bash exige `permissionMode` à chaque tour (archive Orcharness `v0.4.7:bash/src/daemon.rs#L592-L616`). Il n’exploite pas `idempotencyKey`. Kernel conserve la preuve d’admission (archive Orcharness `v0.4.7:kernel/host/src/session/queue.rs#L77-L94`).

**Critères.** Pour `harness_send` puis `harness_resume`, couper le lien après admission, redémarrer et rejouer la même clé. Attendre un seul tour, une seule exécution et une preuve durable sans clé en clair. Refuser la même clé avec un autre texte ou mode. Sans capacité annoncée, l’envoi reste incertain, sans réessai automatique. Tester `plan`, `auto`, `full` (YOLO) et le refus explicite d’un mode absent.

## US-4 Projets

Je veux connaître les possibilités du dossier avant de lancer une tâche.

**Observé hors Git.** `harness_changes` renvoie `Git could not read Bash changes`. Démarrer en worktree renvoie `Bash worktree placement needs a Git repository`.

**Code.** `harness_folder_kind` répond toujours `folder` (archive Orcharness `v0.4.7:bash/src/daemon.rs#L514-L517`), mais Bash accepte un worktree sur un dépôt avec commit (archive Orcharness `v0.4.7:bash/src/changes.rs#L38-L66`).

**Critères.** Tester sur l’hôte un chemin absent, un dossier simple, un dépôt vide puis un dépôt avec commit. Vérifier les motifs Kernel (archive Orcharness `v0.4.7:kernel/core/src/harness/placement.rs#L27-L49`) `missing`, `no-repository`, `no-commit`, puis `worktree`. Hors Git, annoncer le diff indisponible et distinguer un échec de lecture. En worktree, modifier un fichier, vérifier le diff et l’original intact. Aucun repli implicite vers le dossier.

## US-5 Approbations

Je veux décider pour chaque connexion HTTPS et retrouver ma décision dans un journal daté.

**Observé.** `budget.usage` et `tool.requested` (archive Orcharness `v0.4.7:bash/src/daemon.rs#L1166-L1190`) arrivent sans `tsMs`.

**Code.** La carte `bash.https` (archive Orcharness `v0.4.7:bash/src/daemon.rs#L864-L916`) accepte seulement `scope=once`. Sa fermeture (archive Orcharness `v0.4.7:bash/src/daemon.rs#L994-L1007`) émet `cardClosed` sans consigner le motif.

**Critères.** En Auto, simuler deux connexions au même hôte. Obtenir deux cartes distinctes, autoriser la première, refuser la seconde. Tester aussi `scope=task` refusé, expiration, arrêt et double réponse. Une seule clôture par carte, aucune autorisation implicite après changement de mode. Retrouver dans `harness_journal` la décision, le motif de clôture, le tour et l’heure sans contenu réseau. Dater les entrées et compteurs à la source. Une date historique inconnue ne produit aucune durée fictive.

## US-6 Transport

Je veux identifier l’hôte d’exécution et retrouver mes sessions sans mélanger les profils.

**Code.** Bash (archive Orcharness `v0.4.7:bash/src/daemon.rs#L159-L189`) requiert Linux, Bubblewrap et `--data` sur un dossier dédié. Le test Linux (archive Orcharness `v0.4.7:bash/tests/daemon.rs#L93-L156`) utilise un socket Unix et un faux CLI. Le test Kernel (archive Orcharness `v0.4.7:kernel/host/tests/orcharness_kerneld_stdio.rs#L127-L160`) utilise `--stdio`.

**Critères.** Documenter un transport distant explicite depuis macOS ou proposer `--stdio` côté Linux. Couper puis rétablir le lien sans lancer de tour. Conserver les chemins Linux côté Bash et les profils Kernel, Bash et orcli séparés. Vérifier que les contrats Kernel RPC 4 restent lisibles sans adaptation Bash.

### Tests de départ dans orcharness

Depuis la racine du dépôt, exécuter la première commande sous Linux avec Bubblewrap et la seconde sur Mac. Les tests emploient leurs propres répertoires temporaires.

```sh
cargo test --locked -p orcharness-bash --test daemon
cargo test --locked -p orcharness-kernel-host --test orcharness_kerneld_stdio -- --exact a_window_calls_the_daemon_it_started_on_its_standard_streams
```
