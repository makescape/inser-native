# Rattachement Agents distant · `inser.attach/1`

US44 · DEV-INS-68 · [Spécification](features/parite-agents/008-distance-partage/spec.md#us44) · [Contrat du lot](features/parite-agents/008-distance-partage/contracts/partage.md#us44)

Retrouver les sessions d’un hôte choisi depuis un autre poste ou le client Web dédié, sans jamais confondre deux machines et sans rien rejouer.

## État dans cette version

| Élément | État |
|---|---|
| Domaine hôte et appareil (`crates/inser-core/src/harness/attachment.rs`, `attachment/client.rs`) | Livré, testé sur doubles en mémoire |
| Transport réseau, authentification de l’appareil, invitation | **Absent.** Le seul transport de production est `Unavailable`, qui refuse tout avec une explication (`availability()`) |
| Annonce par le Kernel ou Bash | Aucune. Aucun daemon ne sert `inser.attach/1` |
| Lien de service local US39 (`service::Attachment`) | Local au profil. `Code::from_local_link` rend toujours `transport_unavailable` : il ne sert jamais de rattachement distant |
| Dossier SSH de l’éditeur (`crate::remote`) | Ne confère aucun droit Agents |
| Client Web dédié (`attachment/web.rs`, `web/agents/`) | Rendu HTML sans script et lecture de formulaire livrés. Aucun serveur HTTP, aucun port |
| Vue native (`pages/harness/attachment.rs`) | Section « Hôtes Agents distants » de la page Harness. En production, elle explique l’absence de transport et ne propose aucune action |
| Brouillons distants (`crates/inser-agents/src/store/attachment.rs`) | Réexportés dans le store et utilisés par le champ de saisie par hôte du banc GPUI |
| Mobile `inser.mobile/1` | Le [protocole d’association](association-appareils.md) fournit le consentement au niveau du domaine. Le transport reste indisponible. |

Aucune capacité simulée n’existe en production. Le double (`attachment/double.rs`) et le banc de recette (`Bench`) ne sont compilés qu’en test ou avec la feature `automation`.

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
9. clé d’idempotence d’une mutation : même clé et mêmes paramètres → même reçu sans écriture ; mêmes clé et paramètres différents → `key_conflict` ;
10. la commande : périmètre (`not_found` pour hors périmètre comme pour inexistant), tour attendu (`turn_changed`), état et révision de la demande (`request_resolved`, `request_expired`, `revision_changed`, `diff_incomplete`), curseur (`cursor_gap`).

Lectures, instantané, pagination et diff sont ceux d’`inser.mobile/1` (50 événements par page et par instantané, diff borné à 200 lignes et 16 384 octets).

## Règles de l’appareil (`client::Desk`)

- Un hôte est rattaché explicitement (`attach`). Une commande ne part que vers l’hôte nommé. Elle n’est jamais reportée vers un autre hôte ni vers le poste local, même si l’hôte disparaît.
- `sync` relit `hello`, la liste des sessions accordées, puis chaque fil demandé par curseur, au plus 20 pages par passage. Un `cursor_gap`, une autre époque ou une page incohérente imposent un instantané avant tout événement. Rien n’est montré avec un trou.
- Un changement de droits ou de propriétaire efface sessions et fils : ils sont relus dans le nouveau périmètre.
- Avant chaque mutation, l’appareil relit `hello` et vérifie l’opération. Hors ligne, en version incompatible, sans transport ou sans droit, rien ne part et rien n’est mis en file. Le texte reste à l’appelant. L’état et la dernière synchronisation restent lisibles.
- Une réponse perdue ou illisible place l’hôte en **effet incertain**. Aucune autre mutation ne part vers lui tant que `reconcile` n’a pas lu le reçu. `receipt_unknown` signifie que rien n’a été admis sur la même autorisation relue. Un changement de compte, de profil ou de génération ne lève jamais une incertitude. Rien n’est jamais renvoyé automatiquement.
- `revoked`, `generation_changed`, `not_paired` et `grant_expired` purgent les sessions, fils et autorisations en cache. L’appareil cesse alors tout appel jusqu’à une nouvelle association. L’effet incertain reste visible.
- `Transport::Failure::Unreachable` certifie que rien n’a été remis. `Lost` signifie que l’effet est incertain. Un futur transport réseau doit choisir `Lost` dès que la requête a pu partir.

## Brouillons distants (`store/attachment.rs`)

`RemoteWork` range chaque brouillon sous `remote_key(hôte, session)`. Sa clé d’idempotence est fixée à la saisie et change avec le texte. Le projet, le tour et l’autorisation ne peuvent pas être substitués lors du renvoi. Une nouvelle saisie reprend le dernier état lu. Le brouillon est retiré au reçu et gardé en cas de refus, de rupture ou de révocation, pour être copié. Pendant un effet incertain, il reste figé. `orphaned` signale un brouillon dont l’hôte n’accepte plus rien sans nouvelle association.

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
- Aucune commande n’exécute quoi que ce soit sur l’appareil. Aucune ne passe par SSH, un accès dossier ou une interposition sur les RPC `harness_*`.
- L’application hôte ne peut pas effacer une copie déjà affichée, copiée ou exportée hors d’Inser.

## Garanties amont manquantes avant activation réelle

| Besoin | Où |
|---|---|
| Transport authentifié entre appareil, compte et client | À concevoir. L’invitation à usage unique est testée sur hôte en mémoire. |
| Annonce et service de `inser.attach/1` par le daemon (identité d’hôte, génération, époque et `seq` en avant, reçus, révision des demandes, échéance) | Kernel et Bash. Aujourd’hui : `harness_journal` lit à rebours, sans époque, Bash n’attribue pas de `seq` en direct, `harness_answer` est sans révision ni clé (voir `mobile/contract/README.md`, section « Divergences ») |
| Persistance des autorisations et des reçus sur l’hôte, avec purge bornée | Hôte |
| Serveur HTTP du client Web, en-têtes CSP, session Web authentifiée | Service dédié, hors du binaire GPUI |
| Envoi depuis le fil principal vers une session distante | Le champ par hôte fonctionne sur le banc. Le fil principal local reste isolé tant que le transport manque. |

## Limites connues

- Le double garde 1 024 reçus par hôte au maximum. Chaque reçu contient l’empreinte SHA-256 de la commande et son périmètre, sans le texte du message. La limite bloque une nouvelle admission avant écriture. Un retrait ou renouvellement purge les reçus de l’ancienne autorisation, désormais inutilisable. Une autorité réelle devra assurer leur persistance.
- La lecture s’arrête après 20 pages et signale une synchronisation incomplète si des événements restent à lire. Relire poursuit au dernier curseur reçu. Un message est limité à 65 536 octets UTF-8.
- Les autorisations du banc expirent une heure après son ouverture.
- `Desk` ne persiste rien. Un redémarrage oublie l’effet incertain. Le futur stockage devra le conserver.
- La clé générée par `Desk::send` combine appareil, horodatage et compteur. Un client persistant devra garantir l’unicité entre deux lancements.
