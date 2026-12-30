# Association d’un appareil · MOB-02

[DEV-INS-74](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-74) · [US45](../../docs/features/parite-agents/008-distance-partage/spec.md#us45) · [Recette MOB-02](../../.usecase/mobile.md) · [Guide poste](../../docs/association-appareils.md)

Volet **association** du rattachement `inser.attach/1` (US44), proposé pour les clients iPhone, iPad, téléphone et tablette Android. Il ne modifie pas `v1/` : le schéma `inser.mobile/1`, ses identités, ses bornes et ses codes restent ceux de [README.md](README.md).

**Aucun transport n’existe pour un vrai téléphone.** En développement, un iPhone simulé sur le Mac de l’hôte s’associe par la [porte locale](../../docs/rattachement-agents.md#iphone-simulé). Ces vecteurs sont servis par le double en mémoire. Les secrets des vecteurs sont synthétiques et ne valent sur aucun hôte.

## Contenu

| Fichier | Rôle | Consommateurs |
|---|---|---|
| `pairing/vectors.json` | Hôtes synthétiques A et B homonymes, neuf cas couvrant MOB-02.1 à MOB-02.3 : invitation, réclamation, relecture du reçu, annulation, horloge de l’hôte, retrait, restriction, appels relus | Hôte, Apple, Android (MOB-05) |

Le code Rust est dans `crates/inser-core/src/harness/attachment/pairing.rs`. Le rejeu est `pairing/tests/vectors.rs`.

## Échange

1. **Invitation, sur l’hôte.** Le propriétaire choisit le compte, le type de client (`mobile`), les projets, les opérations, la durée de l’accès (`durationMs`, au plus 30 jours) et la validité de l’invitation (`ttlMs`, au plus 15 minutes). L’hôte refuse une portée qu’il ne pourrait pas accorder (`consent_invalid`). Un client `mobile` obtient au plus les quatre capacités de `inser.mobile/1` et `turn.send`, chacune au choix du propriétaire. `session.create` lui est toujours refusé. L’hôte garde l’empreinte SHA-256 du secret, jamais le secret.
2. **Ticket, hors bande.** L’appareil reçoit `invitation`, les dates d’émission et de fin de validité sur l’hôte, le libellé de l’hôte, la destination `{ hostId, profile, ownerGeneration, account, client }`, la portée `{ projects, operations, durationMs }` et le secret (32 à 256 caractères ASCII visibles). Pour l’iPhone simulé, il tient dans un code `inser://pair/`, version 2 : le ticket, l’adresse de la porte et le nom des projets, en base64url d’un JSON ([exemple](attach/code.json)).
3. **Réclamation.** L’appareil envoie `claim` avec l’invitation, le secret, la destination et la portée lues. Appareil, compte et type de client viennent de l’authentification du transport. L’hôte contrôle dans l’ordre : contrat, hôte, paramètres, invitation et secret, réclamation déjà faite, annulation ou verrouillage, génération, horloge de l’hôte, profil, compte et client, portée **identique**, accès déjà actif, puis le consentement.
4. **Reçu.** `{ invitation, hostId, profile, ownerGeneration, device, account, client, grantVersion, projects, operations, expiresAtMs, atMs }`. L’appareil ne l’utilise que s’il correspond exactement au ticket, avec `expiresAtMs = atMs + durationMs`.
5. **Après reconnexion.** Les droits relus (`hello`) ne doivent jamais dépasser ceux du reçu, sur la même destination. Une version plus récente peut seulement réduire.

## Règles

- **Dates et identité.** La date du reçu doit appartenir à la période de validité de l’invitation, fin exclue. La date de relecture peut être ultérieure. Le compte du client doit encore être celui du reçu au rattachement. Une réduction répétée à périmètre inchangé conserve la même version et la même échéance.
- **Usage unique.** Une invitation consommée par un appareil est refusée à tout autre (`invitation_used`). Aucun appareil n’est ajouté.
- **Reçu après perte.** Une réponse perdue rend l’association incertaine sur l’appareil. Il lit `receipt` (même corps, geste `receipt`) avant toute autre réclamation. `receipt` ne consomme rien et ne crée rien. `receipt_unknown` signifie que rien n’a été admis. Le même réclamant qui rejoue `claim` à l’identique reçoit le même reçu, sans nouvelle autorisation.
- **Retrait concurrent.** Si l’appareil a été retiré avant la relecture, `receipt` rend `revoked`. Si les droits ont changé depuis, `superseded`.
- **Expiration et horloge.** Seule l’horloge de l’hôte juge. Une horloge revenue avant l’émission rend aussi `invitation_expired`.
- **Annulation.** Une invitation annulée rend `invitation_cancelled`. Une invitation déjà consommée ne s’annule pas : retirer l’appareil.
- **Secret.** Un secret erroné rend `invitation_unknown`, comme une invitation inconnue. Cinq erreurs verrouillent l’invitation (`invitation_cancelled`). Une association déjà faite se relit toujours par l’appareil qui l’a obtenue. Un secret ne sert pas deux invitations. Aucune vue, aucun reçu et aucun diagnostic ne contiennent le secret ou son empreinte.
- **Aucune extension automatique.** Une portée différente, plus large ou plus étroite, rend `scope_mismatch`. Un appareil déjà actif n’est pas remplacé par une nouvelle invitation (`already_paired`). Sur l’hôte, la restriction ne fait que réduire, sans prolonger l’échéance.
- **Chaque appel est relu.** Après l’association, l’hôte relit l’autorisation en vigueur à chaque lecture ou commande (`not_found` hors périmètre, `operation_missing`, `revoked`, `grant_changed`). Une copie locale des droits ne sert jamais une requête.

## Codes

`contract_incompatible`, `wrong_host`, `invalid_params`, `invitation_unknown`, `invitation_expired`, `invitation_used`, `invitation_cancelled`, `invitation_limit`, `destination_mismatch`, `scope_mismatch`, `already_paired`, `consent_invalid`, `generation_changed`, `revoked`, `grant_expired`, `superseded`, `receipt_unknown`. Côté appareil seulement : `receipt_mismatch`, `uncertain`, `host_offline`, `transport_unavailable`. Tout autre code se lit `unknown` : résultat incertain, lire le reçu.

## Rejouer les vecteurs

Chaque étape porte `op` (`invite`, `claim`, `receipt`, `cancel`, `clock`, `revoke`, `restrict`, `change_owner`, `call`), l’hôte qui reçoit le geste et l’attendu (`expect.ok`, sous-ensemble exact, ou `expect.error`). `lose: true` signale une réponse perdue après traitement. `devices`, `invitationState`, `rights` et `admitted` décrivent l’état de l’hôte après l’étape. Pour `call`, la cible est la dernière autorisation de l’appareil sur cet hôte.

```sh
cargo test --locked --offline -p inser-core --lib pairing
```

Un succès sur le double ne remplace pas la vérification du contrat réel.
