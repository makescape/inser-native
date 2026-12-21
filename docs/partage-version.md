# Partager une version · US48

[Spécification](features/parite-agents/008-distance-partage/spec.md#us48) · [Contrat](features/parite-agents/008-distance-partage/contracts/partage.md#us48) · [Recette](features/parite-agents/008-distance-partage/quickstart.md#us48) · [Bibliothèque](bibliotheque-projet.md)

Un invité reçoit un accès limité à une seule version de la bibliothèque, en lecture ou en
commentaire, jusqu'à une échéance ou une révocation. Il ne voit ni le projet, ni le fil, ni
les outils, ni les autres versions.

**Aucun service de partage n'existe aujourd'hui.** L'application ne propose qu'une
simulation locale : les liens commencent par `inser-simulation://` et ne s'ouvrent que dans
le lecteur invité simulé de ce poste. Rien n'est envoyé hors de la machine. Une demande de
partage réel est refusée (`noService`).

## Partager depuis la fiche de version

Dans **Parcourir la bibliothèque**, ouvre l'historique d'un document puis choisis
**Partager la vN avec un invité (simulation locale)** sur la version voulue.

1. Choisis les pièces. Les textes sont retenus d'office. Une image n'est pas expurgée : elle
   reste exclue jusqu'à ce que tu la coches.
2. Choisis le droit (lecture seule par défaut, ou lecture et commentaire) et la durée
   (1 heure, 1 jour, 7 jours ou 30 jours).
3. **Aperçu de la vue invitée** montre exactement ce que l'invité recevra. Les chemins
   personnels, le dossier du projet, l'identifiant de la session et celui du profil sont
   remplacés par `[…]`. Changer les pièces annule l'aperçu.
4. **Créer le lien** n'est possible qu'après l'aperçu. Le lien n'est remis qu'une fois.
   **Afficher le lien à copier** le montre dans un champ que tu sélectionnes et copies
   toi-même. Rien n'est écrit dans le presse-papiers.
5. La liste **Liens invités** donne pour chaque invité son droit, son état (actif, expiré,
   révoqué), son échéance et le nombre de retours. Le bouton de révocation agit dès la
   prochaine action de l'invité. **Retours sur la vN** liste les commentaires admis, y
   compris après révocation ou expiration.

Seuls l'auteur de la version (rédacteur ou propriétaire) et le propriétaire du projet peuvent
partager. Un lecteur du projet ne partage pas. Les droits sont relus dans la bibliothèque à
chaque aperçu, création, suivi et lecture des retours. Le créateur d'un lien peut toujours le
révoquer.

## Lecteur invité simulé

**Lecteur invité simulé** ouvre un lien collé. Il ne reçoit que le dossier des partages et
le lien, sans session de bibliothèque, ni projet, ni fil. Il affiche la version partagée, ses
textes, la taille des images et les commentaires déposés par ce lien. Avec le droit de
commentaire, choisis la pièce visée puis écris ton retour. Entrée ou **Envoyer** valide.

Un refus (lecture seule, lien révoqué ou expiré, lien d'une autre forme) est affiché. Le
brouillon reste dans son champ pour être copié. Après révocation ou expiration, le contenu
partagé disparaît de l'écran et toute nouvelle lecture est refusée. Le même texte renvoyé sur
la même pièce n'ajoute rien (« Déjà reçu »).

## Contrat `inser.guest/1`

Le contrat est décrit dans `inser_core::harness::guest`. Il est distinct de
`inser.attach/1` (US44). Un invité ne devient jamais un appareil associé, ni un membre du
projet.

| Méthode | Effet | Contrôle |
|---|---|---|
| `guest.open` | Page : titre, numéro, pièces, commentaires de ce lien | Secret, révocation, échéance |
| `guest.piece` | Une pièce, une page ou une miniature | Idem, relu après le chargement |
| `guest.comment` | Un commentaire sur une zone (pièce, lignes) | Idem, droit de commentaire, relu sous verrou |

Toute autre demande (projet, fil, outils, autre version) est refusée avec `outside`. Un
partage inconnu et un secret faux donnent le même refus, `notFound`. Les refus ne
contiennent ni chemin, ni identifiant, ni lien. Les codes sont `notFound`, `readOnly`,
`expired`, `revoked`, `outside`, `invalid`, `requestReused`, `noService`, `busy` et
`unavailable`.

Un commentaire a sa propre identité, dérivée du partage et de la demande, ainsi que sa
version, sa zone, son auteur invité et son statut (`admitted`). La même demande avec le même
texte retrouve le commentaire admis. La même demande avec un autre texte est refusée
(`requestReused`). Une révocation et un commentaire prennent le même verrou : le
commentaire est admis avant la révocation, ou refusé.

## Stockage

Les partages sont rangés à côté de la bibliothèque du profil, sous
`<data_dir>/library/<empreinte-du-profil>/guest`. Les dossiers sont en `0700` et les
fichiers en `0600` sous Unix.

| Emplacement | Rôle |
|---|---|
| `shares/<partage>.json` | Version, droit, durée, échéance, révocation, empreinte du secret |
| `objects/<aa>/<sha256>` | Pièces expurgées, figées à la création |
| `comments/<projet>/<version>/<demande>.json` | Commentaires admis, immuables |
| `write.lock` | Verrou des écritures |

Le secret d'un lien n'est jamais écrit, seule son empreinte l'est. Un lien perdu ne se
retrouve pas : révoque-le puis partage de nouveau. La projection est copiée à la création.
Une version publiée ensuite n'élargit donc pas un lien. Les pièces sont vérifiées par
empreinte à chaque lecture. Aucun journal ne reçoit de lien, de secret ni de contenu invité.

## Service réel attendu

Un partage hors du poste demande un service à concevoir. Il n'est pas implémenté. Ce service
devra :

- recevoir la projection expurgée et figée, jamais la bibliothèque ni la session ;
- authentifier le secret du lien et contrôler le droit, l'échéance et la révocation à chaque
  page, pièce, miniature et commentaire ;
- dédupliquer les commentaires par identité de demande et conserver ceux qui ont été admis ;
- appliquer une révocation dès la requête suivante, y compris pendant un téléchargement ;
- n'associer l'invité à aucun appareil, hôte ou projet ;
- ne rien publier sans accord explicite et sans environnement de recette autorisé.

Une copie déjà téléchargée par l'invité ne peut pas lui être retirée.

## Vérification et limites

- `cargo test --offline --locked -p inser-core --lib guest` : contrat et stockage, avec une
  bibliothèque jetable et une horloge fictive. Il couvre le périmètre de la v2 après une v3,
  la lecture seule, les demandes hors partage, la révocation pendant la saisie et pendant le
  chargement d'une pièce, l'échéance, les doublons, les droits et l'absence de service.
- `cargo test --offline --locked -p inser-agents-shell --lib guest` : la fixture rendable
  `guest_share_view_and_simulated_reader_render_share_comment_and_refuse` rend la fiche
  et le lecteur simulé en anglais puis en français.

Limites :

- les tests ne qualifient ni un lecteur invité réel, ni un réseau, ni un client Web ou
  mobile ;
- un auteur retiré du projet ne voit plus ses partages, mais ses liens restent valides jusqu'à
  leur échéance ; le propriétaire du projet peut les révoquer ;
- les images ne sont pas expurgées ;
- l'expurgation des textes repose sur des motifs (chemins personnels absolus, valeurs
  privées connues de la session) : relis l'aperçu avant de partager.
