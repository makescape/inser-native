# Associer un téléphone ou une tablette · MOB-02

DEV-INS-74 · US45 · FR-045 · AC-45.1 et AC-45.3 · T235 et T239 · [Contrat d’association](../mobile/contract/PAIRING.md) · [Rattachement US44](rattachement-agents.md) · [Recette](../.usecase/mobile.md)

Choisir depuis le poste à quel hôte, quels projets et quelles actions chaque appareil a accès, voir sa dernière synchronisation, puis le retirer sans arrêter le travail de l’hôte.

## État dans cette version

| Élément | État |
|---|---|
| Domaine hôte et appareil (`crates/inser-core/src/harness/attachment/pairing.rs`) | Livré, testé sur doubles en mémoire |
| Association d’une autre copie d’Inser, sur cet ordinateur ou sur un autre joint par SSH | Livrée par le [transport local](rattachement-agents.md#transport-local) et le [tuyau SSH](rattachement-agents.md#autre-ordinateur) : même domaine, vrai socket, clés épinglées, droits et reçus écrits |
| Transport vers un téléphone ou une tablette, remise du ticket | **Absent pour un vrai téléphone** (`pairing_availability()`). En développement, un iPhone simulé sur ce Mac s’associe par la [porte locale](rattachement-agents.md#iphone-simulé) |
| Vue native (`pages/harness/pairing.rs`) | Section « Téléphones et tablettes associés » de la page Application. En production, elle explique l’absence de transport et ne propose aucune action |
| Vecteurs hors ligne (`mobile/contract/pairing/vectors.json`) | Livrés pour MOB-05, sans changer `mobile/contract/v1/` |
| Clients Apple et Android | Inchangés |

Aucune capacité simulée n’existe en production. Le double (`pairing/double.rs`) et le banc (`PairBench`) ne sont compilés qu’en test ou avec la feature `automation`.

## Sur l’hôte

- `Authority::invite(Offer, Secret)` émet une invitation à usage unique pour exactement cette portée. Rien n’est accordé avant sa réclamation. Seule l’empreinte du secret est gardée. Au plus 16 invitations attendent en même temps.
- `Authority::pair(PairCall)` sert la réclamation ou la relecture du reçu. Elle reprend `consent` d’US44 et ne crée l’autorisation qu’après avoir vérifié la destination et la portée (voir le [contrat](../mobile/contract/PAIRING.md#échange)).
- `Authority::cancel_invitation`, `revoke` et `restrict` sont les gestes du propriétaire. `restrict` réduit seulement et garde l’échéance. Élargir exige une nouvelle invitation.
- `Authority::rights_receipt(device)` rend le reçu du dernier changement (accord, réduction, retrait). Il est marqué pris en compte quand l’appareil relit la nouvelle version ou reçoit son refus `revoked`.
- `Authority::last_seen(device)` donne le dernier appel servi, à l’heure de l’hôte.
- `Authority::answer` relit l’autorisation à chaque appel : ni `Grant::mobile_access`, ni une copie d’autorisation ne servent une requête.

## Sur l’appareil (`Enrollment`)

- Avant tout envoi, l’identité authentifiée de l’appareil (compte, type de client) doit correspondre au ticket.
- Un seul geste à la fois. Hors ligne ou sans transport, rien n’est remis et l’invitation reste utilisable. Une réponse perdue rend l’association **incertaine** : `reconcile` lit le reçu, rien n’est renvoyé à l’aveugle.
- Un refus de l’hôte est définitif pour ce ticket. Un reçu non conforme au ticket est refusé (`receipt_mismatch`) et jamais utilisé.
- `attach` ne rattache l’hôte qu’après une association conforme. `confirm(hello)` refuse des droits relus plus larges que le reçu.

## Vue native

Réglages → Application → « Téléphones et tablettes associés / Paired phones and tablets ».

- **Production** : l’absence de transport est expliquée, la règle « aucune extension automatique » est rappelée, aucune action n’est proposée.
- **Recette** : l’hôte « Atelier · host-1 » et son horloge simulée. Actions « Inviter le téléphone (lecture seule, beta) », « Le téléphone utilise l’invitation », « Réutiliser l’invitation », « Annuler l’invitation », « Horloge de l’hôte +16 min » et « Synchroniser les appareils ». Chaque invitation montre son état, son destinataire, sa portée et sa validité, jamais son code. Chaque appareil montre son type, son état, son compte, son échéance, ses projets, ses opérations, sa dernière synchronisation, le reçu du dernier changement de droits et ce qu’il voit. Actions par appareil : « Tenter une écriture », « Lecture seule sur beta » et « Retirer ».

## Recette hors ligne contrôlée

Uniquement sur doubles synthétiques, sans réseau, sans port, sans secret ni profil réel, horloge système intacte :

```sh
INSER_HARNESS=mock INSER_PAIR_RECIPE=mob02 cargo run -p inser-app --features automation
```

Le parcours US44 (`INSER_ATTACH_RECIPE=us44`) reste séparé et inchangé.

Ouvrir Réglages, puis Application, section « Téléphones et tablettes associés ». Effectuer les étapes en anglais puis en français :

1. `recipe-tablet` est actif sur alpha et beta. `recipe-phone` n’est pas rattaché.
2. **MOB-02.1** : « Inviter le téléphone », puis « Le téléphone utilise l’invitation ». `recipe-phone` voit seulement `ses-b (beta)`. « Tenter une écriture » sur `recipe-phone` affiche un refus de l’hôte.
3. **MOB-02.2** : « Réutiliser l’invitation » est refusé et le nombre d’appareils ne change pas. Inviter de nouveau puis « Annuler l’invitation » : l’invitation est annulée. Inviter encore, « Horloge de l’hôte +16 min », puis « Le téléphone utilise l’invitation » : refus d’invitation expirée, aucun appareil ajouté.
4. **MOB-02.3** : « Retirer » `recipe-phone`, puis « Synchroniser les appareils ». Le téléphone affiche « Accès retiré » et ne voit plus rien. Le reçu du retrait est pris en compte. La tablette reste active et voit les deux fils avec la suite du travail de l’hôte.
5. « Lecture seule sur beta » sur la tablette : le reçu attend la reconnexion. « Synchroniser les appareils » : le reçu est pris en compte et la tablette ne voit plus que beta.

Tests de référence (sans pipe ni préfixe) :

```sh
cargo test --locked --offline -p inser-core --lib pairing
cargo test --locked --offline -p inser-core --features automation --lib attachment
cargo test --locked --offline -p inser-agents-settings --lib pairing
```

## Limites connues

- Aucun transport ne relie un vrai téléphone : ni QR, ni remise du ticket, ni authentification. Un succès sur le double ou entre deux copies d’Inser ne remplace pas la vérification sur un appareil réel.
- Entre deux copies d’Inser, le secret vient du générateur du système. Invitations, reçus de droits et dates sont écrits par l’hôte. Une association interrompue est écrite par l’appareil et se rapproche après une relance.
- Le type de client `mobile` est servi et testé par le transport local, mais l’interface n’invite que des copies d’Inser (`desktop`).
- `Authority::source()` reste lisible par le code de l’hôte lui-même. Les appareils n’atteignent l’hôte que par `answer` et `pair`.
- L’application hôte ne peut pas effacer une copie déjà affichée ou exportée hors d’Inser.
