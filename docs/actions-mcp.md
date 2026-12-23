# Contrôler Inser · propositions d’action MCP (US43)

[Spécification](features/parite-agents/007-services/spec.md#us43) · [Contrat](features/parite-agents/007-services/contracts/services.md#us43) · [Recette](features/parite-agents/007-services/quickstart.md#us43) · [Serveur de lecture (US42)](controle-mcp.md)

Un client MCP autorisé peut **proposer** de créer une session, d’envoyer un message, de guider le tour qu’il a observé ou de demander son arrêt. Il ne décide jamais : chaque demande attend une décision unique de l’utilisateur sur le Board, puis passe par les chemins locaux d’Inser.

## Principes

- **Droits individuels, éteints au départ.** Un droit par client, projet et action, avec un plafond (1, 3 ou 10). Il s’accorde dans « Contrôler Inser » → client → « Actions ». Aucune catégorie de lecture n’en donne. Le projet doit déjà être lisible par ce client. Toute modification d’un droit change sa révision et refuse ce qui attend (`rights_changed`).
- **Quatre outils distincts, sans commande générale.** `create_session`, `send_message`, `guide_turn` et `stop_turn` ne sont listés que pour les actions que le client détient. S’y ajoute `get_request_status`, en lecture. Un client sans aucun droit garde exactement le serveur de lecture de l’US42 : un outil d’action est refusé comme `read_only`.
- **Proposition seulement.** Un outil d’action enregistre une demande `pending` et rend un reçu. Aucun outil, argument (`approved`, `mode`…) ni méthode ne décide : `approve_*`, `deny_*` et `harness_*` sont refusés.
- **Reçu lié.** L’identité d’une demande est (client, opération, `requestKey`). Elle porte l’empreinte SHA-256 du contenu (cible, tour, texte). La même clé avec le même contenu rend le reçu connu, à chaque étape et même en concurrence. Avec un autre contenu, elle est refusée (`key_conflict`). Une même clé chez un autre client constitue une autre demande.
- **Décision unique, locale.** `ControlMcp::decide(id, approve)` n’est appelé que par le Board. Approuver revérifie tout et réserve une place du plafond.
- **Revérifié avant l’effet.** `take_admissions()` contrôle le serveur, l’autorisation et son échéance, la révision du droit, le profil (identité hachée `draft_profile`), le projet, la session et le tour exacts, ainsi que le guidage offert par le moteur. Ensuite, `AgentsStore::admit_external` revérifie le lien, le profil, la session, le projet, `visible_turn`, `steer_offer` et `can_stop_turn`, puis appelle **le chemin local** correspondant :

  | Action | Chemin local | Réglée « faite » quand |
  |---|---|---|
  | Créer | `begin_task` avec l’agent et le mode par défaut de l’utilisateur, dans le dossier du projet (une copie du Kernel si les travailleurs sont activés). Le mode n’est **jamais** `full` : ramené à `auto`. | la session existe |
  | Envoyer | `queue_message` (écrit, puis envoyé ou mis en file, comme un message tapé) | le message est accepté par la file |
  | Guider | `steer_turn(session, tour, texte)` (« Guider ce tour », US01) | accusé `steered` |
  | Arrêter | `stop_with_ack` vérifie le tour et n’utilise aucun autre geste en cas de refus | le Kernel a confirmé la commande |

Les Kernel 0.6.1 et 0.6.8 acceptent un numéro de tour pour guider. Pour arrêter, le RPC n’accepte que la tâche. Inser vérifie donc le tour juste avant l’appel. Si le tour change dans l’intervalle entre l’envoi et l’exécution, le Kernel ne fournit aucune garantie atomique. Une réponse manquante reste incertaine et la session reste ouverte.

- **Un effet au plus.** Un refus **avant tout effet** rend la place du plafond. Un effet incertain (réponse perdue, consigne non confirmée) passe à `indeterminate`, reste compté et n’est **jamais rejoué**. La même demande rend alors ce reçu.
- **Retrait.** La révocation du client, l’extinction du serveur, la modification du droit ou l’échéance (10 minutes, bornée par l’autorisation, horloge du serveur) refusent les demandes `pending` et `approved` non admises. Leurs reçus restent visibles sur le bureau ; le client révoqué n’obtient plus rien.
- **Bornes.** 8 demandes en attente par client, 64 reçus par client autorisé (jamais oubliés tant qu’il l’est), 256 en tout (seuls les reçus réglés de clients retirés partent). Texte de 8 000 caractères au plus, clé `^[A-Za-z0-9._:-]{1,128}$`.

## Outils et reçus

| Outil | Arguments (tous requis) | Annotations |
|---|---|---|
| `create_session` | `requestKey`, `project` (id de `list_projects`), `prompt` | `readOnlyHint: false` |
| `send_message` | `requestKey`, `session`, `text` | `readOnlyHint: false` |
| `guide_turn` | `requestKey`, `session`, `turn`, `text` | `readOnlyHint: false` |
| `stop_turn` | `requestKey`, `session`, `turn` | `destructiveHint: true` |
| `get_request_status` | `request` (id du reçu) | `readOnlyHint: true` |

`get_session_status` ajoute `turn` (le tour qui travaille, ou `null`), mais seulement pour un client qui peut guider ou arrêter dans ce projet.

Reçu : `{ request, operation, status, project, session?, turn?, expiresAt, awaiting?, reason?, readOnly: false }`. Les valeurs de `status` sont `pending`, `admitted`, `done`, `refused` et `indeterminate`. Les valeurs de `reason` sont `denied`, `expired`, `revoked`, `server_off`, `rights_changed`, `limit_reached`, `turn_changed`, `target_unavailable`, `profile_changed`, `not_supported` et `engine_refused`.

Refus immédiats d’une proposition, sans demande enregistrée : `not_found` (hors périmètre ou inexistant, indiscernables), `not_permitted`, `key_conflict`, `limit_reached`, `turn_changed` (autre tour ou tour fini), `not_supported`, `too_many_requests` et `unavailable` (harness pas prêt, profil inconnu). Chacun est consigné au journal local des refus, sans argument.

## Bureau

Dans les réglages, ouvre « Contrôler Inser » et autorise un client en lecture. Dans « Actions », choisis les droits et leurs plafonds par projet. Changer un droit annule les propositions correspondantes qui attendent encore. Un changement de profil coupe les connexions et efface les droits, les reçus, les consignes et les origines de l’ancien profil. Sous Unix le chemin de connexion est privé et temporaire.

Dans le Board, « Demandes externes » indique le nombre de décisions à prendre. Vérifie le client, le projet, l’effet et la cible. « Relire la demande » dévoile la consigne entière avant de proposer « Approuver une fois ». Le refus est possible dès la liste. Une carte issue d’une création mentionne le client à côté du projet. Les décisions en attente restent accessibles même au-delà de vingt demandes. Les reçus récents indiquent le résultat et proposent d’ouvrir la session quand elle existe.

## Code

| Rôle | Fichier |
|---|---|
| Droits, demandes, reçus, décision, admission, outils | `crates/inser-core/src/control_mcp/actions.rs` (+ `protocol.rs`, `control_mcp.rs`, `model.rs`) |
| Admission par les chemins locaux, réglage des guidages | `crates/inser-agents/src/store/approvals/external.rs` |
| Instantané (tour, guidage offert, profil haché), textes FR/EN, `install_external` | `crates/inser-agents/src/settings/mcp/control.rs` |
| Grille des droits | `crates/inser-agents-settings/src/pages/mcp/control.rs` |
| Entrée compacte et surface | `crates/inser-agents-shell/src/board/control_mcp.rs`, `board.rs` |

La page des réglages prépare la publication et les décisions avant toute activation du serveur. Le Board observe les demandes du même serveur. Ces raccords sont idempotents.

## Tests

```
cargo test --offline --locked -p inser-core --lib control_mcp
cargo test --offline --locked -p inser-agents --lib external_requests
cargo test --offline --locked -p inser-agents --lib settings::mcp::control
cargo test --offline --locked -p inser-agents-settings --lib pages::mcp
cargo test --offline --locked -p inser-agents-shell --lib board::control_mcp
```

Ils utilisent uniquement des clients, des données et une horloge synthétiques, avec le harness simulé, en mémoire. Aucun serveur, client, modèle ni réseau réel.

## Recette sur le bureau

1. Dans un profil de test, autoriser une lecture sur un seul projet. Vérifier le refus de créer une session avant toute permission.
2. Permettre de demander une création et un envoi, chacun une fois. Proposer une création comportant plus de 160 caractères, couper la connexion et répéter deux fois avec la même clé. Vérifier que les trois reçus désignent la même demande. Changer le texte à clé constante doit échouer.
3. Vérifier l’absence de création et le refus d’un accord côté client. Ouvrir le Board, lire la fin de la consigne et approuver une fois. Constater une seule nouvelle session. Vérifier son origine et son reçu, puis le refus d’une deuxième création.
4. Demander un envoi vers la nouvelle session et le refuser dans le Board. Vérifier le motif `denied` côté client.
