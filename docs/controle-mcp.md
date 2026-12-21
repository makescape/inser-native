# Contrôler Inser · serveur MCP de lecture (US42)

[Spécification](features/parite-agents/007-services/spec.md#us42) · [Contrat](features/parite-agents/007-services/contracts/services.md#us42) · [Recette](features/parite-agents/007-services/quickstart.md#us42)

Un autre assistant peut **suivre** des sessions choisies d'Inser, sans copier leur historique et sans aucun droit d'agir. Ce serveur est distinct du client MCP d'Inser (« Serveurs MCP », `mcp.json`, `harness_mcp_*`), qui consomme des outils tiers.

## Principes

- **Éteint au lancement**, et toujours éteint après la fermeture d'Inser. Il ne vit que le temps de l'application ouverte. Aucun service persistant (extension distincte).
- **Une autorisation par client nommé** : projets admis, catégories de lecture (projets, sessions, résumé d'activité), durée (15 min, 1 h, 8 h ou jusqu'à la fermeture, 24 h au plus). Elle vit en mémoire. Aucun fichier de réglages n'est écrit, et rien ne survit à la fermeture.
- **Vérifiée à chaque requête**, page comprise : serveur allumé, client connu, non retiré, non expiré, périmètre et catégories.
- **Lecture seule par défaut.** Trois outils de lecture, tous annotés `readOnlyHint` : `list_projects`, `list_sessions` (paginé), `get_session_status`. Aucune ressource, aucun prompt, aucune entrée RPC générale.
- **Rien de sensible n'est publié.** Inser publie un instantané réduit en mémoire (`ControlSnapshot`) : clé de projet (chemin, jamais rendu), état, date de dernière activité, compteurs (approbations et questions en attente, fichiers modifiés). Ne sont jamais publiés : titre, message, transcript, sortie, compte, moteur, texte d'erreur, variable d'environnement ou chemin. Les projets sont montrés par leur dernier segment de dossier. Une session sans dossier n'est jamais publiée. Une session dont le dossier vaut exactement `<dataDir>/sessions/<tâche>` (le dossier que le Kernel réel crée à une session « Sans projet ») n'est pas publiée non plus, `dataDir` étant le dossier de données annoncé par le harness connecté (`harness_status`) ; un vrai projet situé ailleurs dont le chemin se termine de la même façon reste publié. Tant que `dataDir` n'est pas connu, la règle de la liste des sessions (suffixe `/sessions/<tâche>`) s'applique, par prudence. L'exclusion ne vaut donc que si le harness range ses sessions sans projet sous le `dataDir` qu'il annonce : le harness simulé annonce un `dataDir` différent du dossier où il les crée, et ses sessions sans projet sont publiées comme projets une fois connecté (comme sur la version précédente).
- **Identifiants opaques propres à chaque client** (HMAC avec une clé tirée au lancement). Deux clients ne partagent aucun identifiant. Un identifiant d'un autre client et un identifiant inventé reçoivent la même réponse `not_found`.
- **Filtré avant pagination.** Les curseurs sont gardés côté serveur, liés au client et à la version de son autorisation, et valables 10 minutes. Une page suivante revérifie chaque session dans le périmètre courant. Une session disparue est signalée par `incomplete`.
- **Retrait immédiat.** Retirer un client efface ses curseurs, supprime sa voie locale et **ferme ses flux ouverts**. Une reconnexion est refusée, y compris avec un ancien curseur. Les autres clients et les sessions d'Inser ne sont pas touchés par ce retrait.
- **Journal local des refus** : date, nom local du client, outil connu, raison. Il garde 200 entrées au plus et ne contient jamais d'argument, de nom d'outil inconnu, d'identifiant demandé ni de curseur. Le client ne reçoit qu'un code neutre. La raison n'est consultable que dans les réglages.

## Canal local

L'identité d'un client vient du **canal**, jamais du contenu d'un message (le `clientInfo` est ignoré).

- Une socket Unix par client, au nom tiré au hasard, en `0600`, dans un dossier `0700` appartenant au compte d'Inser (`default_endpoint_dir()` : `$XDG_RUNTIME_DIR/inser-control` ou `$TMPDIR/inser-control`). Un dossier ouvert à d'autres, appartenant à un autre compte ou désigné par un lien est refusé. Un chemin de voie trop long pour une socket (plus de 103 octets) est refusé sans rien créer. Le chemin est gardé tel qu'il est formé : avec un dossier temporaire relatif (`TMPDIR=./tmp` en développement, sans `XDG_RUNTIME_DIR`), il est relatif et ne vaut que depuis le dossier où Inser a été lancé.
- Chaque connexion doit venir du même compte du système (`peer_cred`) ; sinon elle est refusée et consignée (`foreign_peer`). Une voie admet au plus 4 connexions simultanées (`too_many_connections`).
- Aucune écoute réseau. Aucun secret n'est intégré : la voie n'a d'effet que tant que le client est autorisé et le serveur allumé.
- Messages JSON-RPC d'une ligne, de 64 Kio au plus ; au-delà, refus sans lecture.
- **Limite assumée** : un autre programme du même compte qui connaît le chemin d'une voie peut s'y connecter. C'est la même frontière que tout serveur MCP stdio local. Le chemin n'est montré que dans les réglages, et retirer le client ferme la voie.

## Côté client MCP (US89)

Dans les réglages, « Ouvrir la voie » affiche la commande stdio à donner au client : **l'exécutable d'Inser lancé en pont**, sans outil externe. Elle existe sous deux formes, chacune avec son bouton de copie et exposée à l'accessibilité par son texte :

- **Commande** (« Copier la commande ») : à coller dans un shell, ou comme commande d'un client qui passe par un shell (par exemple `claude mcp add inser -- <commande>`). Chaque chemin est cité s'il contient une espace ou une apostrophe :

  ```
  '/Applications/Mon Inser.app/Contents/MacOS/inser' --control-mcp-bridge '/var/folders/…/T/inser-control/0123456789abcdef.sock'
  ```

- **Configuration JSON** (« Copier la configuration JSON ») : l'entrée d'un serveur pour un client qui lit `command` et `args` sans shell, à placer sous le nom choisi dans `mcpServers` :

  ```json
  {"command": "/Applications/Mon Inser.app/Contents/MacOS/inser", "args": ["--control-mcp-bridge", "/var/folders/…/T/inser-control/0123456789abcdef.sock"]}
  ```

Les deux formes portent le chemin de la voie tel qu'Inser l'a ouvert, et la commande est toujours affichée seule : ni `cd`, ni `exec`, ni parenthèses. Avec un dossier temporaire relatif (développement), le chemin est relatif et ne vaut que depuis le dossier où Inser a été lancé (son dossier courant, qu'il ne change jamais) : une ligne sous la commande le dit et nomme ce dossier ; s'il ne se lit pas ou ne s'écrit pas en texte, la ligne le dit sans nommer de dossier. C'est à l'utilisateur ou au client de lancer le pont depuis ce dossier ; lancé d'un dossier où ce chemin ne mène à aucune voie, il s'arrête avec le code `2` sans rien écrire sur sa sortie standard (avec `TMPDIR=../tmp`, deux dossiers frères mènent à la même voie). Avec un chemin absolu, aucune ligne de plus.

Le pont (`inser_core::control_mcp::run_bridge_command`, autour de `bridge_unix`) :

- est traité par `crates/inser-app/src/main.rs` **avant** GPUI, la migration et l'initialisation du profil, comme `--harness-owner`. Il ne lit que ses arguments : ni profil, ni réglage, ni variable d'environnement, aucun fichier écrit. Sa sortie standard ne porte que les messages MCP de la voie ; ses messages vont sur la sortie d'erreur, en anglais (la langue du profil n'est pas lue), sans chemin ;
- n'a aucun droit de plus que la voie : identité du client, projets, catégories et lecture seule sont décidés par Inser à chaque requête ;
- s'arrête avec le code `0` quand le client ferme son entrée standard, `1` quand Inser ferme la voie pendant la session (retrait, expiration, extinction, changement de profil, fermeture d'Inser, connexion de trop), y compris entrée standard encore ouverte, `2` quand aucune voie ne répond au départ (voie retirée ou jamais ouverte, profil quitté, Inser arrêté), `64` pour des arguments incorrects (un seul chemin attendu) ; un chemin relatif est résolu contre le dossier courant du pont, comme avec `nc -U`, et sans voie à ce chemin depuis ce dossier le pont s'arrête avec le code `2` ;
- partage la voie : deux ponts lancés avec la même commande sont le même client (mêmes identifiants, même périmètre), dans la limite de 4 connexions simultanées.

La voie change à chaque ouverture et disparaît à la fermeture d'Inser : la commande est à recopier après un redémarrage. Si Inser est déplacé, la commande copiée avant le déplacement ne trouve plus l'exécutable. `nc -U <chemin de la voie>` reste un équivalent manuel.

Quand Inser ferme la voie, le pont remet d'abord au client tout ce qu'Inser a envoyé avant de fermer, chaque ligne en entier, puis s'arrête. Il le fait même si l'écriture vers la voie échoue au même moment (plusieurs requêtes en vol).

Limites connues :

- **Exécutable déplacé** : la commande copiée contient le chemin de l'exécutable qui tournait (`current_exe()`), et un déplacement, une suppression (binaire sous `target/`) ou une mise à jour qui le remplace imposent de recopier la commande.
- **Sortie standard pleine** : un client qui garde sa sortie ouverte sans la lire bloque le pont, même après un retrait. Le retrait est alors constaté à l'activité suivante, comme avec `nc -U`.
- **Raisons de refus génériques** : certains refus rendus au client nomment encore une raison générale (`read_only`, `not_offered`).
- **Ancrage insensible à la casse** : la reconnaissance d'une session sans projet (`<dataDir>/sessions/<tâche>`) ignore la casse, comme la liste des sessions ; sur un système de fichiers sensible à la casse, un vrai projet qui ne diffère de ce dossier que par sa casse voit ses sessions écartées.

## Réglages

Page « Serveurs MCP », section **« Contrôler Inser »** (EN « Control Inser »), placée sous les serveurs consommés et distincte d'eux :

- interrupteur « Serveur MCP local » éteint au démarrage. La note précise les données masquées et la nécessité d’un accord local pour chaque action.
- par client : nom, état (actif ou expiré), échéance, ce qu'il lit (« Lit alpha · Projets, Sessions »), usage (lectures, dernière lecture, refus), voie et commande à copier, « Ouvrir la voie », « Retirer » avec confirmation (« Les sessions continuent ») ;
- « Autoriser un client » : nom, projets connus d'Inser, catégories (le résumé d'activité suppose les sessions), durée ;
- section « Refus » : les 20 plus récents, gardés sur cet ordinateur jusqu'à la fermeture, avec un bouton « Effacer ».

Les libellés existent en anglais puis en français (`tr` / `tr_format!`).

## Code

| Rôle | Fichier |
|---|---|
| Domaine, autorisations, journal | `crates/inser-core/src/control_mcp.rs`, `control_mcp/model.rs` |
| Protocole MCP et outils | `crates/inser-core/src/control_mcp/protocol.rs` |
| Flux, socket Unix, pont stdio | `crates/inser-core/src/control_mcp/transport.rs` |
| Cycle de vie (`Core::control_mcp`, `Core::shutdown`) | `crates/inser-core/src/lib.rs` |
| Instantané réduit depuis le store, textes FR/EN | `crates/inser-agents/src/settings/mcp/control.rs` |
| Section des réglages et fixture | `crates/inser-agents-settings/src/pages/mcp/control.rs` |

## Cycle de vie

`Core::new` crée le serveur éteint. La page MCP installe le publieur avant de proposer de l’activer. Pour configurer un client Unix local, copier la commande ou la configuration JSON affichée (voir « Côté client MCP »). Ce chemin est réservé au client. La version Windows ne propose aucune connexion entrante.

Éteindre le serveur coupe les flux. Changer de profil retire également les clients autorisés et invalide le formulaire en cours, même si le projet garde le même chemin. Quitter Inser ferme les voies et efface les autorisations.

## Demandes d’action (US43)

Un accès en lecture seul ne permet aucune action. Le client qui essaie reçoit le code `read_only`. Avec « Actions », on peut lui permettre de proposer des actions par projet et d’en suivre les reçus. Chaque demande exige une décision dans le Board. Voir [le protocole des demandes](actions-mcp.md).

## Origine dans le fil (US90)

Une demande approuvée part avec son origine quand l’hôte annonce `messageOriginProtocol: 1` dans `harness_status`. L’origine contient le nom local du client, tel qu’il a été donné dans les réglages, et l’identifiant opaque de la demande (`r_…`). Elle ne contient jamais la `requestKey`. Elle part sur les quatre parcours : `harness_start` pour la création, `harness_steer` pour le guidage, `harness_send` pour un message, et `harness_resume` quand ce message rouvre une session fermée ou en échec (`store/approvals/external.rs`, variantes `*_from` du store). Un message mis en file garde son origine dans la file persistée (`QueuedMessage.origin`, champ facultatif). Elle survit à un redémarrage. « Modifier » rend le message au brouillon : il repart sans origine. Après un refus de quota, le renvoi inchangé du message garde son origine ; la demande de continuation qu’inser rédige n’en a jamais. Un message écrit sur le bureau n’en a jamais.

L’hôte garde l’origine avec le message. Il la rend sur la seule ligne utilisateur que ce message produit (`Entry.origin`), en direct comme en relecture, et cela vaut aussi pour `/goal`. Le fil écrit alors, sous le message ou sous la carte d’objectif, « Envoyé par <client> » (« Sent by <client> »). Le nom y est en texte brut, sur une ligne, limité à 64 caractères. Les caractères de contrôle, de direction et de largeur nulle, les blancs autres que l’espace, les espaces de bord ou doublés y sont échappés visiblement (`\u{202E}`), jamais retirés, et la barre oblique inverse est doublée : deux clients différents ne se lisent jamais pareil, ni à l’écran, ni dans le nom accessible, ni dans l’infobulle. Le journal des réglages les échappe aussi : dans la forme du JSON (`\u202E`) pour la charge, qui reste du JSON valide, et comme dans le fil pour le résumé. La demande d’origine figure dans le nom accessible et dans l’infobulle. Le chat latéral montre la même légende, par le même composant. L’étiquette ne s’affiche que si l’hôte annonce l’origine. La dernière annonce lue sur la connexion reste valable : un lien qui retombe un instant ou un statut relu sans le champ ne la fait pas clignoter, et un statut illisible ne l’ouvre pas. Un tour lancé par le harness n’a aucune étiquette, et inser ne déduit jamais l’origine d’un texte, d’un rang ou d’un autre message. La carte du Board et les files d’attente ne changent pas.

Sans cette annonce (Kernel 0.6.1 ou 0.6.8, Bash), rien n’est envoyé, écrit ni montré. Les requêtes restent alors identiques à celles d’avant US90, puisqu’un hôte ancien ignorerait le champ sans rien dire. Le harness simulé sert le protocole avec `INSER_MOCK_MESSAGE_ORIGIN=1`, sous les formes du Kernel candidat (`amont/90-message-origin`).

## Tests

```
cargo test --locked --offline -p inser-core --lib control_mcp
cargo test --offline --locked -p inser-agents --lib settings::mcp::control
cargo test --offline --locked -p inser-agents-settings --lib pages::mcp
cargo test --offline --locked -p inser-agents --lib origin
cargo test --offline --locked -p inser-agents-ui --lib origin_tests
```

Ces tests n'utilisent que des données, une horloge et des clients synthétiques. Les flux sont des paires anonymes en mémoire, ou des sockets Unix éphémères dans un dossier de test neuf. Aucun réseau, profil ni programme réel.

US89 · `control_mcp::tests::bridge` lance le pont en **vrais processus** : le binaire de test se comporte comme Inser quand son premier argument est `--control-mcp-bridge` (il passe au pont avant `main`, comme l'aiguillage de `main.rs`). La commande affichée est collée telle quelle dans `/bin/sh -c`, la configuration JSON est lancée sans shell, avec un environnement vidé (`PATH` vide, `HOME`, `INSER_DATA_DIR` et `TMPDIR` dans un dossier qui doit rester vide). Les mêmes scénarios se rejouent sur un exécutable `inser` construit :

```
INSER_CONTROL_BRIDGE_EXE=/chemin/absolu/vers/inser cargo test --locked -p inser-core --lib pont_binaire_inser_reel -- --ignored
```

## Recette de lecture

Dans deux projets de test, autoriser un client différent par projet. Vérifier les listes courtes, les compteurs et les pages suivantes. Essayer un curseur de l’autre projet et une session extérieure. Consulter le journal. Retirer le premier client avec une lecture en cours et constater sa déconnexion. Vérifier que le second peut encore lire. Éteindre le serveur puis essayer une reconnexion.
