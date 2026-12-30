# Rattachement Agents distant · `inser.attach/1`

US44 · DEV-INS-68 · [Spécification](features/parite-agents/008-distance-partage/spec.md#us44) · [Contrat du lot](features/parite-agents/008-distance-partage/contracts/partage.md#us44)

Retrouver les sessions d’un hôte choisi depuis une autre copie d’Inser, sans jamais confondre deux hôtes et sans rien rejouer.

**Portée de cette version : un seul utilisateur, sur un ou deux ordinateurs.** Deux copies d’Inser se relient par un socket Unix privé de l’hôte. D’un ordinateur à l’autre, OpenSSH relie ce socket : l’utilisateur doit déjà avoir un accès SSH au compte de l’hôte. Un vrai téléphone, un navigateur et un lien public ne peuvent pas se connecter. En développement seulement, un iPhone **simulé sur le même Mac** le peut. Voir [iPhone simulé](#iphone-simulé).

## État dans cette version

| Élément | État |
|---|---|
| Domaine hôte et appareil (`crates/inser-core/src/harness/attachment/mod.rs`, `attachment/client.rs`) | Livré, testé sur doubles et sur le transport local |
| Transport local authentifié (`attachment/link/`) | Livré sur macOS et Linux, fermé par défaut. Voir [Transport local](#transport-local) |
| Source vivante (`attachment/live.rs`, `crates/inser-agents/src/nearby/source.rs`) | Livrée pour Kernel et Bash : sessions, fil, demandes, réponse « une fois », message lié au dernier tour lu. Créer un fil n’est pas offert |
| Autre ordinateur, par OpenSSH (`attachment/link/tunnel.rs`) | Livré sur macOS et Linux. Voir [Autre ordinateur](#autre-ordinateur) |
| iPhone simulé sur ce Mac (`Host::open_door`, `crates/inser-attach`) | En développement seulement. Voir [iPhone simulé](#iphone-simulé) |
| Connexion directe à un autre ordinateur, sans SSH | **Absente.** `availability()` le dit et `Unavailable` refuse tout |
| Annonce par le Kernel ou Bash | Aucune. Aucun daemon ne sert `inser.attach/1` : la fenêtre de l’hôte le fait, tant qu’elle est ouverte |
| Lien de service local US39 (`service::Attachment`) | Local au profil. `Code::from_local_link` rend toujours `transport_unavailable` : il ne sert jamais de rattachement distant |
| Dossier SSH de l’éditeur (`crate::remote`) | Ne confère aucun droit Agents |
| Client Web dédié (`attachment/web.rs`, `web/agents/`) | Rendu HTML sans script et lecture de formulaire livrés. Aucun serveur HTTP, aucun port |
| Vue native (`pages/harness/nearby.rs`) | Réglages › Application : « Autre copie d’Inser », « Suivre une autre copie d’Inser », « Lire un fil partagé » |
| Repère des appareils connectés (`crates/inser-agents-shell/src/followers.rs`) | Barre de titre, ou pied de la barre latérale en Studio |
| Banc de recette (`pages/harness/attachment.rs`) | Section « Autres postes et appareils ». En production, elle renvoie à « Suivre une autre copie d’Inser » et dit ce qui reste impossible |
| Brouillons distants (`crates/inser-agents/src/store/attachment.rs`) | Réexportés dans le store et utilisés par le champ de saisie par hôte du banc GPUI |
| Mobile `inser.mobile/1` | Le [protocole d’association](association-appareils.md) fournit le consentement au niveau du domaine. Pour un vrai téléphone, le transport reste indisponible. |

Aucune capacité simulée n’existe en production. Le double (`attachment/double.rs`) et le banc de recette (`Bench`) ne sont compilés qu’en test ou avec la feature `automation`.

## Transport local

```
 Copie A (hôte)                                          Copie B (appareil)
┌──────────────────────────────┐                       ┌──────────────────────┐
│ daemon Kernel ou Bash        │                       │ Desk, en mémoire     │
│        ▲                     │   socket Unix 0600    │        ▲             │
│        │ RPC harness_*       │   TLS 1.3 mutuel      │        │             │
│ store ─┴─ source ─ Authority ◄───────────────────────► Device               │
│                    │         │   clés épinglées      │        │             │
│                 host.json    │                       │   device.json        │
└──────────────────────────────┘                       └──────────────────────┘
```

**Ouverture.** Rien n’existe avant un geste : ni dossier, ni clé, ni socket. « Ouvrir l’accès » crée `<profil>/nearby/s` (`0600`) dans un dossier `0700`. Le choix vaut jusqu’à « Fermer l’accès », relances comprises. Aucun port, aucune adresse, aucune annonce. La seule exception est la porte de l’iPhone simulé, un geste à part, en développement.

**Identité.** Chaque côté a une clé Ed25519 et la prouve à chaque connexion (rustls, TLS 1.3 seul, clés publiques brutes RFC 7250). L’identifiant d’un hôte ou d’un appareil est l’empreinte de sa clé. L’appareil n’accepte que la clé de l’hôte nommé par le code. L’hôte tire l’appareil de la clé, le compte de l’utilisateur du processus pair (attesté par le système) et le type de client du protocole négocié. Aucun message ne contient de champ d’identité.

**Association.** Un code `inser-local://pair/…` à usage unique, valable 15 minutes, porte la destination, la portée et un secret. L’hôte n’en garde que l’empreinte. Le code quitte l’écran et la mémoire d’Inser dès qu’il est consommé, annulé ou échu. Une copie faite dans le presse-papiers y reste.

**Nom affiché.** Le libellé d’un hôte suit la même règle que la liste des sessions (`machine.rs`) : « Cet ordinateur » sur un profil protégé (`ORCHARNESS_MASK_HOST` absent ou différent de `0`), sans que le nom du poste soit lu. Le dossier d’un profil choisi s’y ajoute pour distinguer deux copies. L’appareil adopte le libellé courant à chaque lecture et n’écrit plus l’ancien.

**Remis ou pas.** L’hôte parle le premier. Un échec avant cette trame est `Unreachable`. Dès qu’un octet de la demande a pu partir, il est `Lost`.

**Retrait.** Il est appliqué puis écrit, et coupe les connexions ouvertes de l’appareil, même au milieu d’une réponse. L’appareil efface alors tout ce qui venait de l’hôte. Si l’écriture échoue, l’accès reste coupé et l’interface prévient qu’une relance pourrait le rendre.

**Reprise du fil.** Ni le Kernel ni Bash n’ont d’époque ou de lecture en avant. L’hôte numérote donc lui-même les lignes de `harness_transcript`. Si le début du fil change, ou après une relance de l’hôte, l’époque change et l’appareil relit un instantané.

### Autre ordinateur

```
 Ordinateur de l’appareil                         Ordinateur de l’hôte
┌──────────────────────────────┐                 ┌──────────────────────────────┐
│ Device ── socket privé t-…   │                 │   socket privé s ── Authority│
│              │               │                 │        ▲                     │
│          ssh -N -L ──────────┼── accès SSH ────┼──► sshd┘                     │
└──────────────┼───────────────┘    existant     └──────────────────────────────┘
      TLS 1.3 mutuel d’Inser, de bout en bout, à travers le tuyau
```

OpenSSH ne fait que transporter. Un accès SSH ne donne aucun droit Agents, et un code sans accès SSH n’atteint personne. Identité, association, droits, retrait et règle « remis ou pas » sont ceux du transport local.

- **Sur l’hôte.** Rien de nouveau à ouvrir : « Ouvrir l’accès », puis « Créer un code ». Le serveur SSH doit être actif (sur un Mac, « Session à distance ») et autoriser les transferts, comme à l’origine (`AllowTcpForwarding`, `AllowStreamLocalForwarding`). Inser ne change aucun de ces réglages.
- **Sur l’appareil.** « Un autre ordinateur », un alias OpenSSH ou `compte@hôte`, puis le code. La clé de l’hôte doit être connue et la connexion se faire sans question. L’accès est gardé dans `device.json` avec l’hôte. Un ancien fichier se lit sans changement.
- **Aucun port.** Un alias qui contient `LocalForward`, `RemoteForward` ou `DynamicForward` est refusé avant la connexion : ces ports s’ouvriraient avec le tuyau.
- **Un `ssh` par hôte**, partagé par les appels et le suivi. Tombé, il est relancé à l’appel suivant. Un échec vaut 3 secondes. Un réseau muet est constaté en 15 à 20 secondes.
- **Aucun processus oublié.** Le tuyau s’arrête au retrait, à l’oubli et à la fermeture. Si Inser est tué, un gardien `sh` arrête `ssh` dès que son entrée se ferme.
- **Compte.** Le numéro d’utilisateur diffère d’un ordinateur à l’autre. L’appareil retient donc, par hôte, le compte que son accès SSH y ouvre. L’hôte le tire toujours de la connexion et refuse tout autre que le sien.
- **Nom affiché.** Un hôte protégé s’appelle « Cet ordinateur » chez lui. D’un autre ordinateur, c’est l’accès SSH saisi qui le nomme.
- **Erreurs.** Clé d’hôte, authentification, réseau, alias qui ouvre des ports, Inser fermé là-bas : chaque cas a sa phrase. Le texte d’OpenSSH cite des machines et des chemins, il n’est ni montré ni journalisé. OpenSSH répond la même chose quand Inser est fermé et quand le serveur interdit les transferts : la phrase nomme les deux causes.
- **Un fil partagé par lien ne passe pas par SSH.** Il ne se lit que sur l’ordinateur de l’hôte.

### iPhone simulé

```
 Inser (hôte)                                   Simulateur, sur le même Mac
┌──────────────────────────────┐              ┌──────────────────────────────┐
│ Authority ◄── porte          │  127.0.0.1   │ inser-attach ◄── app Swift   │
│               un port, fermé │◄─────────────┤ (interface C)                │
│               par défaut     │ TLS 1.3      │ graine dans le trousseau     │
└──────────────────────────────┘ mutuel       └──────────────────────────────┘
```

Un simulateur ne peut pas ouvrir le socket Unix de l’hôte. L’hôte ouvre donc une **porte** : un port TCP de cette machine.

- **Développement seulement.** `Host::open_door` n’est pas compilé dans une version publiée. Un profil laissé porte ouverte par une version de développement n’y ouvre rien (`crates/inser-attach/tests/published.rs`).
- **Fermée par défaut.** Réglages › Application › « Autre copie d’Inser » : ouvrir l’accès, puis « Ouvrir un port local ». Le choix et le port valent jusqu’à « Fermer », relances comprises. Fermer l’accès ferme aussi la porte.
- **`127.0.0.1` seulement.** Rien sur le réseau ne l’atteint, pas même un vrai iPhone. N’importe quel programme de la machine peut s’y présenter : sans clé associée ni code, il n’obtient rien. Huit pairs non prouvés au plus attendent en même temps, chacun quelques secondes.
- **Un téléphone, rien d’autre.** La porte ne sert que le client `mobile`. Une autre copie d’Inser ou un lecteur de fil partagé y est refusé.
- **Code.** « Code pour : L’iPhone simulé » donne `inser://pair/…`, version 2. Il porte l’adresse de la porte et le nom des projets, montrés avant d’accepter. Usage unique, 15 minutes. Fermer la porte le retire de l’écran.
- **Droits.** Lire, répondre une fois, envoyer un message : le propriétaire choisit. Un téléphone ne crée jamais de fil.
- **Durée.** Sept jours proposés pour un iPhone, une heure pour une autre copie d’Inser ; le propriétaire choisit. Un téléphone garde une copie de ses fils, effacée avec son accès.
- **Même code des deux côtés.** `crates/inser-attach` compile les fichiers d’`attachment/` qui servent à un appareil, sans la moitié hôte (feature `host`). `sh tools/attach.sh` produit la bibliothèque du simulateur, son en-tête et son module dans `target/attach/`.
- **Un suivi par appareil.** Le nouveau remplace l’ancien : des suivis quittés prenaient sinon les 32 places de tous. Voir [Appareils connectés](#appareils-connectés).
- **Essayer sans simulateur.** `cargo run -p inser-attach --example phone` est un téléphone en ligne de commande. `--example host` est un hôte à harness simulé, qui compte ses effets et ne lit rien de l’utilisateur.

### Appareils connectés

Un appareil est **connecté** tant qu’il suit l’hôte. Une lecture isolée ne compte pas.

- **Ce que voit le propriétaire.** Un repère bleu dans la fenêtre des agents donne le nombre d’appareils connectés. Un clic mène à la liste, dans Réglages › Application. Sans appareil connecté, il n’y a pas de repère. La liste se met à jour seule à chaque connexion, coupure, première lecture et retrait.
- **Départ.** Une app quittée ou tuée est vue en 2 secondes environ. Une app **gelée** par son système garde sa connexion ouverte : l’appareil répond à chaque signe de l’hôte par une trame vide, et 15 secondes de silence après un signe finissent le suivi. L’hôte envoie un signe au moins toutes les 30 secondes : un gel se voit donc en moins de 50 secondes.
- **Appareil plus ancien.** Il ne répond pas aux signes : son suivi reste ouvert, comme avant. Son gel n’est pas vu.
- **Nom.** L’appareil peut donner un nom au début de chaque suivi (`name`, 1 à 40 scalaires Unicode). Il sert à l’affichage, jamais aux droits : l’identifiant court, tiré de la clé, reste à côté. Un nom vide, trop long, bordé d’espaces, ou qui contient un caractère de contrôle ou une marque de sens d’écriture est ignoré. Il est gardé dans `host.json` et effacé au retrait.

### Secrets

Un secret reconnu ne quitte pas l’hôte. L’appareil, téléphone ou autre copie d’Inser, lit `[secret]` à la place, dans les titres, les messages, les plans, et le résumé et le détail des demandes.

- **Même règle que le partage d’un fil** (`inser_core::secrets`) : clés privées, jetons à préfixe connu, en-têtes d’autorisation, adresses avec identifiants, valeurs données à un nom de secret, en anglais et en français. Dans une phrase (« le mot de passe de la base est … », « utilise le mot de passe … »), la valeur doit mêler lettres et chiffres, sur 8 caractères au moins. Une valeur reconnue une fois dans un fil, message ou demande, est retirée de tout ce fil : messages, titre et demandes, y compris là où rien ne la signale. Les valeurs connues restent en mémoire, jamais sur disque.
- **Titre.** La liste part souvent avant le fil. Si un titre contient un mot qui pourrait être un secret (au moins 8 caractères, lettres et chiffres, hors numéro de ticket), l’hôte lit d’abord ce fil, une fois par lancement et 2 secondes au plus par appel. Tant que le fil n’est pas lu, ce mot est remplacé.
- **Ce qui n’est pas reconnu.** Un mot de passe que rien ne nomme, ou fait de simples mots dans une phrase, une valeur nommée seulement dans un autre fil, un nom de client, du code privé. Un appareil associé reste un appareil de confiance.
- **Demande masquée.** L’appareil n’a pas tout sous les yeux : la demande part avec `denyOnly: true`, comme une demande réservée au poste. Dans le doute, une valeur est masquée : un diff dont une ligne ressemble à `token = …` se tranche donc aussi sur l’hôte.
- **Reconnu après coup.** Un secret nommé plus tard change une ligne déjà servie, donc l’époque du fil. L’appareil relit un instantané et remplace ce qu’il avait.
- **Avant toute coupe.** Le masquage passe sur le texte entier, puis les bornes s’appliquent : un jeton coupé ne serait plus reconnu.

### Décision unique

1. L’appareil relit la demande et répond à la révision affichée, une fois.
2. L’hôte vérifie les droits, la révision et l’échéance (30 minutes), puis écrit la décision **avant** de la tenter.
3. La réponse passe par le même verrou qu’un clic sur le poste (`AgentsStore::answer_from_device`), puis par `harness_answer`, portée « une fois ». Le daemon ne prend qu’une réponse par carte.
4. Le perdant reçoit `request_resolved`, avec la décision prise et son auteur (`host` ou `device`).

Sans réponse claire du daemon, la décision est **incertaine** des deux côtés, relances comprises. Une réponse tardive du daemon la règle, sous Kernel comme sous Bash. Sinon, le journal du Kernel (`permission.decided`) peut la prouver. Bash ne journalise pas ses décisions : le propriétaire dit alors ce qui s’est passé.

Une carte encore ouverte ne prouve pas que rien n’a été pris tant que la réponse est peut-être en route. Une décision arrêtée **avant** d’être envoyée au daemon, par exemple parce que le fichier a changé, est refusée tout de suite (`host_refused`) : rien ne reste en doute et le poste affiche la raison.

`decide_on_host` : une carte qui nomme un dossier (`Card.root`), demande la confiance d’un projet ou un secret, ou dont une valeur a été [masquée](#secrets), ne s’approuve que sur le poste. L’appareil peut la refuser. Le refus porte le `rootId` de la carte. La demande lue l’annonce par `denyOnly: true` : l’appareil ne propose alors que « Refuser ». Un hôte plus ancien n’envoie pas ce champ et refuse l’accord au moment de la réponse.

### Reçu

`receipt { key }` dit ce qu’est devenue une action dont la réponse s’est perdue.

| Réponse | Sens |
|---|---|
| Reçu | Admise, et le daemon l’a prise |
| `unknown` | L’hôte ne peut rien affirmer : issue pas encore connue, ou projet qui n’est plus accordé à l’appareil |
| `receipt_unknown` | Rien n’a été pris, et cette clé **n’agira plus jamais**, même si la demande arrive en retard |

- Le registre et les actions en cours se lisent d’un seul tenant : l’hôte ne dit jamais « admise » pour se raviser ensuite.
- Un changement de droits, un retrait ou une échéance n’effacent pas les reçus. L’appareil relit ce que ses propres actions sont devenues tant que leur projet lui est accordé. Un autre compte ou un autre type de client sur la même clé n’hérite de rien. Un nouveau propriétaire repart de zéro.
- `receipt_unknown` est écrit avant d’être annoncé. Si l’écriture échoue, la réponse est `unknown`.
- Après `receipt_unknown`, un nouvel essai porte une **autre clé**. L’ancienne reçoit `receipt_unknown`.

### Message

Le droit « Lire, répondre et envoyer » se choisit à la création du code. Une association existante ne le reçoit pas : il faut un nouveau code.

1. L’appareil envoie le texte avec le dernier tour qu’il montre et une clé.
2. L’hôte vérifie les droits, relit le fil et refuse si le tour a changé ou si l’agent travaille. Rien n’attend à la place de l’utilisateur. Il écrit ensuite la clé et le tour, **jamais le texte**, avant de tenter l’envoi.
3. Le message part comme celui d’un client MCP (`AgentsStore::send_from_device`) : même session, même moteur, même mode, sans personne réputée répondre aux cartes. Un mode choisi sur le poste pour la suite s’applique aussi. Une session fermée se rouvre.
4. `harness_send` ou `harness_resume` porte `expectedTurn` et la clé. Le daemon compare le tour au moment d’admettre le message. Si le fil a bougé entre-temps, il refuse et la clé reste libre.
5. Après une réponse perdue, `harness_send_admission` dit si la session a pris cette clé. Cette lecture n’envoie rien. Sans preuve, le propriétaire relit son fil et tranche.

Un avis bref sur le poste dit qu’un message vient d’une copie associée. Le fil ne le retient pas : aucun daemon n’annonce encore `messageOriginProtocol`. Sur l’appareil, le texte reste dans son champ jusqu’à ce que l’hôte l’ait pris. Après un retrait, il se recopie encore. Il n’est pas écrit sur le disque : fermer Inser l’efface.

Le droit demande `sendAdmissionProtocol: 1`, annoncé par Kernel et Bash. Un daemon plus ancien ignorerait `expectedTurn`, donc Inser ne propose pas l’envoi avec lui et le dit des deux côtés.

### Notification

`attachment/alert.rs` prépare, par appareil et par demande, la charge `{ "contract": "inser.mobile/1", "alert": "<aléatoire>" }`. Elle ne contient ni titre, ni chemin, ni texte, ni nom d’hôte. **Elle n’est jamais envoyée** : aucun service de notification n’est configuré.

### Fichiers

Tout est sous `<profil>/nearby/` (`0700`, fichiers `0600`, un seul processus à la fois).

| Fichier | Contenu | Borne |
|---|---|---|
| `host.key`, `device.key` | Clés privées Ed25519 | une chacune |
| `host.json` | Ouverture, autorisations, reçus (empreinte de la commande), invitations (empreinte du secret), décisions et messages incertains (sans leur texte), alertes | 1 024 reçus (le plus ancien d’une autorisation passée cède sa place), 128 clés dites inconnues par appareil, 256 invitations, 64 appareils, 256 alertes |
| `device.json` | Hôtes rejoints, accès SSH de chacun, reçu d’association, effet incertain, date de lecture. Le code d’une association interrompue y reste jusqu’à son rapprochement | 32 hôtes |
| `threads/` | [Fils partagés](partage-version.md#partager-un-seul-fil) | 64 liens, 4 Mio par fil |
| `s`, `lock` | Socket et verrou | |
| `t-…` | Bout local d’un tuyau SSH, retiré avec lui | un par hôte |

Un fichier illisible n’ouvre rien et reste en place. Aucun titre, message ni chemin d’un hôte n’est écrit sur l’appareil.

### Modèle de menace

| Menace | Réponse |
|---|---|
| Autre utilisateur de la machine | Dossier `0700`, socket `0600`, utilisateur du pair vérifié |
| Copie d’Inser non associée | Peut seulement présenter une invitation ; cinq secrets faux verrouillent celle-ci |
| Autre processus qui se fait passer pour l’hôte | Clé épinglée par le code |
| Serveur SSH ou réseau hostile | Clé d’hôte SSH déjà connue exigée, puis TLS mutuel d’Inser à travers le tuyau |
| Accès SSH d’un tiers à ce compte | **Non couvert** : il peut déjà lire les clés et le profil |
| Rejeu, réponse perdue, double réponse | Clé d’idempotence, reçu écrit, révision, verrou unique, daemon arbitre |
| Appareil retiré | Refus avant toute lecture, connexions coupées, cache effacé |
| **Programme malveillant du même utilisateur** | **Non couvert** : il peut lire les clés et le profil |
| **Ancienne copie de `host.json` remise en place** | **Non couvert** : elle rendrait un accès retiré depuis |

### Essayer avec deux copies

Compiler une fois, puis ouvrir deux terminaux. Garder des chemins courts : un socket Unix accepte environ 100 caractères.

```sh
cargo build --locked --offline -p inser-app --features automation
mkdir -p /tmp/inser-a /tmp/inser-b

# Terminal 1 : l’hôte, avec le vrai harness
INSER_DATA_DIR=/tmp/inser-a ORCHARNESS_KERNEL_DATA=/tmp/inser-a/kernel ORCHARNESS_BASH_DATA=/tmp/inser-a/bash target/debug/inser

# Terminal 2 : l’appareil ; il n’a besoin d’aucun harness
INSER_DATA_DIR=/tmp/inser-b INSER_HARNESS=mock target/debug/inser
```

1. **A** : ouvrir un projet, envoyer un message, attendre la fin du tour. Réglages › Application › « Ouvrir l’accès ».
2. **A** : activer le projet, choisir « Lire, répondre et envoyer », puis « Créer un code » et le copier.
3. **B** : Réglages › Application › « Suivre une autre copie d’Inser », coller le code, « Associer ». L’hôte passe « En ligne ». « Lire » ouvre le fil.
4. **A** : provoquer une demande d’approbation. Elle apparaît seule sur B avec son contenu entier. **B** : « Approuver une fois ». La carte disparaît de A, un avis dit d’où vient la réponse. Sur B, l’avis nomme la demande et s’efface à la suivante.
5. **A** : provoquer une seconde demande et répondre sur A. Sur B, elle devient « Demande tranchée ».
6. **B** : écrire sous le fil, Entrée. Le message part une fois, l’agent de A répond, B lit la réponse. Pendant le tour, « Envoyer » est inactif.
7. **A** : menu de la session › « Partager ce fil… » › « Créer le lien », copier. **B** : « Lire un fil partagé », coller. Poursuivre le fil sur A : B ne voit pas le nouveau tour.
8. **A** : révoquer le lien. Sur B, le contenu disparaît en 5 secondes au plus.
9. **A** : « Retirer » l’appareil. B affiche « Accès retiré » et ne montre plus aucun fil.
10. Quitter A puis le rouvrir en mode Agents : l’accès est toujours ouvert, l’appareil toujours retiré.
11. Refaire 1 à 9 après avoir choisi **Bash** dans Réglages › Application. Une association encore active suit le même projet sous l’autre harness.

Fermer les deux copies puis supprimer `/tmp/inser-a` et `/tmp/inser-b`.

Tests de référence :

```sh
cargo test --locked --offline -p inser-core --lib -- harness::attachment harness::guest harness::private_files
cargo test --locked --offline -p inser-agents --lib -- nearby
cargo test --locked --offline -p inser-agents-settings --lib -- nearby
cargo test --locked --offline -p inser-agents-shell --lib -- share_thread
```

`link::tests::two_processes` relance le binaire de test comme second processus. `link::tests::far` joue l’autre ordinateur avec un faux `ssh`. Le même essai avec le vrai OpenSSH lance un `sshd` jetable sur 127.0.0.1 et ne tourne que sur demande :

```sh
cargo test --locked --offline -p inser-core --lib -- link::tests::far::real_openssh --ignored
```

En développement, `INSER_AGENTS_SSH_CONFIG` désigne une configuration OpenSSH de recette, en `0600`, hors de tout dépôt.

## Identités

- **Hôte** : identifiant stable (`hostId`) et libellé. Deux hôtes peuvent porter le même libellé, le même projet, la même session et la même demande. Toute clé locale est qualifiée par l’hôte : `remote_key(hostId, sessionId)` → `remote:<longueur>:<hostId>:<sessionId>`.
- **Propriétaire** : `ownerGeneration`. Un nouveau propriétaire rend caduques toutes les autorisations précédentes (`generation_changed`, appareils `stale`).
- **Appareil** : `device`, `account` et `client` (`desktop`, `web`, `mobile`) viennent de l’authentification du transport, jamais d’un champ saisi. Une autorisation desktop ne sert ni au Web ni à un autre compte.
- **Autorisation** : `grantVersion`, croissante sur l’hôte à chaque consentement.
- **Journal** : `{ epoch, seq }` par session, comme en `inser.mobile/1`.

## Consentement sur l’hôte

`Authority::consent(Consent)` lie l’appareil, le compte, le type de client, l’hôte, le profil, la génération du propriétaire, les projets, les opérations et la durée. Il est refusé si :

| Cas | Code |
|---|---|
| appareil ou compte vide | `invalid_params` |
| autre hôte | `wrong_host` |
| autre profil, projet absent ou inconnu, durée ≤ 0 ou > 30 jours | `consent_invalid` |
| autre génération | `generation_changed` |
| opération non offerte par l’hôte, ou sans ses prérequis | `consent_invalid` (`operation` jointe) |
| client mobile avec une opération hors `inser.mobile/1` | `consent_invalid` |

Prérequis : lire le fil suppose de lister les sessions. Lire une demande suppose de lire le fil. Décider suppose de lire la demande et son diff. Envoyer ou créer suppose de lire le fil.

Un nouveau consentement remplace le précédent et incrémente `grantVersion` : les ordres préparés sous l’ancienne version reçoivent `grant_changed`. `revoke(device)` retire l’accès sans arrêter le travail de l’hôte.

## Opérations

Les quatre premières portent le nom de la capacité mobile v1.

| Opération | Commande | Écrit |
|---|---|---|
| `sessions.read` | `sessions`, `receipt` | non |
| `thread.read` | `snapshot`, `events` | non |
| `diff.read` | `request` | non |
| `decision.once` | `decide { session, request, revision, decision, key }` | oui |
| `turn.send` | `send { session, turn, text, key }` | oui |
| `session.create` | `create { project, title, text, key }` | oui |

`hello` n’exige aucune opération. Il rend `Welcome` : hôte, profil, génération, version d’autorisation, projets, opérations offertes et effectives, échéance, bornes.

Chaque appel porte `target { hostId, ownerGeneration, grantVersion }`. La cible n’a pas de valeur par défaut. Une cible vide ou inconnue n’atteint aucune machine.

## Ordre des contrôles sur l’hôte

1. version du contrat (`contract_incompatible`, avec `supported`) ;
2. hôte visé (`wrong_host`) ;
3. association pour cet appareil, ce compte et ce client (`not_paired`) ;
4. révocation (`revoked`, sans autre donnée) ;
5. génération du propriétaire (`generation_changed`) ; `0` n’est admis que pour le premier `hello` ;
6. échéance (`grant_expired`) ;
7. version d’autorisation, sauf `hello` (`grant_changed`, `current` jointe) ;
8. opération effective (`operation_missing`, `operation` jointe) ;
9. clé d’idempotence d’une mutation : même clé et mêmes paramètres → même reçu sans écriture ; mêmes clé et paramètres différents → `key_conflict` ; clé déjà dite inconnue → `receipt_unknown` ;
10. la commande : périmètre (`not_found` pour hors périmètre comme pour inexistant), tour attendu (`turn_changed`), état et révision de la demande (`request_resolved`, `request_expired`, `revision_changed`, `diff_incomplete`), curseur (`cursor_gap`).

Lectures, instantané, pagination et diff sont ceux d’`inser.mobile/1` (50 événements par page et par instantané, diff borné à 200 lignes et 16 384 octets).

## Règles de l’appareil (`client::Desk`)

- Un hôte est rattaché explicitement (`attach`). Une commande ne part que vers l’hôte nommé. Elle n’est jamais reportée vers un autre hôte ni vers le poste local, même si l’hôte disparaît.
- `sync` relit `hello`, la liste des sessions accordées, puis chaque fil demandé par curseur, au plus 20 pages par passage. Un `cursor_gap`, une autre époque ou une page incohérente imposent un instantané avant tout événement. Rien n’est montré avec un trou.
- Un changement de droits ou de propriétaire efface sessions et fils : ils sont relus dans le nouveau périmètre.
- Avant chaque mutation, l’appareil relit `hello` et vérifie l’opération. Hors ligne, en version incompatible, sans transport ou sans droit, rien ne part et rien n’est mis en file. Le texte reste à l’appelant. L’état et la dernière synchronisation restent lisibles.
- Une réponse perdue ou illisible place l’hôte en **effet incertain**. Aucune autre mutation ne part vers lui tant que `reconcile` n’a pas lu le reçu. `receipt_unknown` signifie que rien n’a été admis sous cette clé et qu’elle ne servira plus. L’appareil ne s’y fie que sur la même autorisation relue, car un hôte plus ancien oubliait ses reçus quand les droits changeaient. Un changement de compte, de profil ou de génération ne lève jamais une incertitude. Rien n’est jamais renvoyé automatiquement.
- `revoked`, `generation_changed`, `not_paired` et `grant_expired` purgent les sessions, fils et autorisations en cache. L’appareil cesse alors tout appel jusqu’à une nouvelle association. L’effet incertain reste visible.
- `Transport::Failure::Unreachable` certifie que rien n’a été remis. `Lost` signifie que l’effet est incertain. Un futur transport réseau doit choisir `Lost` dès que la requête a pu partir.

## Brouillons distants (`store/attachment.rs`)

`RemoteWork` range chaque brouillon sous `remote_key(hôte, session)`. Sa clé d’idempotence est fixée à la saisie et change avec le texte. Le projet, le tour et l’autorisation ne peuvent pas être substitués lors du renvoi. Une nouvelle saisie reprend le dernier état lu. Le brouillon est retiré au reçu et gardé en cas de refus, de rupture ou de révocation, pour être copié. Pendant un effet incertain, il reste figé. Si l’hôte répond `receipt_unknown`, le brouillon reste sous une clé neuve et ne repart que sur un geste. `orphaned` signale un brouillon dont l’hôte n’accepte plus rien sans nouvelle association.

## Client Web dédié

- `web::page(View)` rend une page complète sans script, sans ressource externe et sans gestionnaire d’événement. Le style vient de [`web/agents/agents.css`](../web/agents/agents.css). Tout contenu est échappé. La politique `web::CSP` est déclarée dans la page et doit aussi être servie en en-tête.
- L’hôte est nommé en permanence par son libellé et son identifiant, avec l’état et la dernière synchronisation. La langue suit `tr`, avec `lang="en"` ou `lang="fr"`.
- Le formulaire `send` porte l’hôte, la génération, la version d’autorisation, la session, le tour lu et une clé fixée au rendu. `web::submit` refuse un champ absent, vide ou dupliqué avant tout appel. Il refuse aussi des droits ou un tour changés depuis le rendu. Un formulaire soumis deux fois rend le même reçu.
- Lecture seule, hors ligne ou révoqué : pas de formulaire, la raison est affichée et le texte reste lisible dans une zone en lecture seule.

## Vue native

La page Harness contient la section « Hôtes Agents distants / Remote Agents hosts », toujours affichée :

- **production** : l’absence de transport est expliquée, l’accès SSH ne confère aucun droit et aucune action n’est proposée ;
- **recette** : chaque hôte est présenté par son libellé, son identifiant, son état, sa dernière synchronisation, sa portée et un éventuel effet incertain. Les actions disponibles sont « Relire », « Déconnecter ou Reconnecter » et « Répondre sur l’hôte ». Chaque appareil associé indique son type, son état, son compte, son échéance, ses projets et ses opérations. Le bouton « Retirer » révoque l’appareil.

## Recette hors ligne contrôlée

Uniquement sur doubles synthétiques, sans réseau, sans port et sans profil réel :

```sh
INSER_HARNESS=mock INSER_ATTACH_RECIPE=us44 cargo run -p inser-app --features automation
```

Ouvrir Réglages, puis Application. Dans « Hôtes Agents distants », effectuer les étapes suivantes :

1. vérifier deux lignes « Atelier · host-a » et « Atelier · host-b » en ligne ;
2. sur B, cliquer sur « Déconnecter » : l’état indique « Hors ligne » et la dernière synchronisation reste affichée ;
3. cliquer sur « Répondre sur l’hôte » puis sur « Reconnecter » : B relit, la demande a disparu ;
4. retirer `recipe-desk` sur B : B affiche « Accès retiré » et sa portée disparaît, tandis que A reste en ligne et `recipe-web` reste actif ;
5. recommencer dans l’autre langue. Préparer un texte sur A et sur B pendant la coupure de B. Entrée ne doit rien admettre. La reconnexion garde B au tour 1. Envoyer explicitement sur B et relire le seul tour 2, le texte de A doit rester local.

Tests de référence (sans pipe ni préfixe) :

```sh
cargo test --locked --offline -p inser-core --lib attachment
cargo test --locked --offline -p inser-core --features automation --lib attachment
cargo test --locked --offline -p inser-agents --lib attachment
cargo test --locked --offline -p inser-agents-settings --lib attachment
```

## Frontières d’exécution

- Le dossier, les processus, le journal et les décisions restent sur l’hôte. L’appareil ne garde qu’un cache en mémoire purgé au constat de la révocation.
- Aucune commande n’exécute quoi que ce soit sur l’appareil. Aucune ne s’exécute par SSH, par un accès dossier ou par une interposition sur les RPC `harness_*` : SSH ne transporte que les trames chiffrées d’Inser.
- L’application hôte ne peut pas effacer une copie déjà affichée, copiée ou exportée hors d’Inser.

## Garanties manquantes

| Besoin | Où |
|---|---|
| Liaison sans accès SSH préalable | À concevoir : découverte, relais, et retrait d’un appareil hors ligne |
| Annonce et service de `inser.attach/1` par le daemon (identité d’hôte, génération, époque et `seq` en avant, reçus, révision des demandes, échéance) | Kernel et Bash. Aujourd’hui : `harness_journal` lit à rebours, sans époque, Bash n’attribue pas de `seq` en direct, `harness_answer` est sans révision ni clé (voir `mobile/contract/README.md`, section « Divergences ») |
| Créer un fil à distance | Le contrat le prévoit (`session.create`), mais l’hôte réel ne l’offre pas : choix du moteur, du mode et de l’emplacement à définir depuis l’appareil |
| Trace des décisions sous Bash | Bash : aucun équivalent de `permission.decided`, une décision sans réponse ne se prouve pas |
| Serveur HTTP du client Web, en-têtes CSP, session Web authentifiée | Service dédié, hors du binaire GPUI |
| Envoi depuis le fil principal vers une session distante | On écrit sous le fil suivi, dans Réglages › Application. Le fil principal ne montre que les sessions de ce poste. |

## Limites connues

- Le double garde 1 024 reçus par hôte au maximum. Chaque reçu contient l’empreinte SHA-256 de la commande et son périmètre, sans le texte du message. La limite bloque une nouvelle admission avant écriture. Un retrait ou renouvellement purge les reçus de l’ancienne autorisation, désormais inutilisable. L’hôte réel applique la même borne et les écrit.
- La lecture s’arrête après 20 pages et signale une synchronisation incomplète si des événements restent à lire. Relire poursuit au dernier curseur reçu. Un message est limité à 65 536 octets UTF-8.
- Les autorisations du banc expirent une heure après son ouverture.
- `Desk` seul ne persiste rien. `link::device::Device` écrit l’effet incertain avant l’envoi et ajoute à chaque clé un nom de lancement aléatoire.
- L’hôte ne sert que tant que sa fenêtre est ouverte et reliée à son harness, en mode Agents. Sinon l’appareil lit « Le harness de cet hôte n’est pas prêt ».
- L’appareil reçoit les 50 derniers événements d’un fil, sans raisonnement ni sortie d’outil. Un message est coupé à 16 Kio.
- Des avis du harness, seuls trois partent : échec du tour, arrêt du tour, limite d’usage atteinte. Leur texte reste sur l’hôte, car il peut citer un compte, un chemin, des skills ou des règles personnelles. Tout avis inconnu est retenu.
- Une fenêtre en consultation seule laisse lire, ni répondre ni recevoir un message.
