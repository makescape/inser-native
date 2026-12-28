# Règles programmées (US40)

[Spécification](features/parite-agents/007-services/spec.md#us40) · [Contrat](features/parite-agents/007-services/contracts/services.md#us40) · [Recette](features/parite-agents/007-services/quickstart.md#us40)

Une règle programmée lance une vérification récurrente bornée, à des heures murales d'un fuseau IANA. Elle remplace, sans les réactiver, les planifications de l'ancien écran (`harness_schedules*`, méthodes retirées).

## Qui possède quoi

| Élément | Propriétaire | Code |
|---|---|---|
| Registre des règles, versions, occurrences, journal | Le service du profil (US39), jamais la fenêtre | `inser_core::harness::schedule` |
| Mise en mots, bilan de migration | Logique cliente | `inser_agents::settings::schedules::rules` |
| Page « Règles programmées » | Interface GPUI | `inser_agents_settings::pages::schedules::rules` |

Un seul `Scheduler` écrit le registre (verrou `schedule.lock`), dans le processus propriétaire du service (`service/owner/rules.rs`). Une fenêtre rattachée lit et change les règles par le socket du service (`service: rules`, `harness::harness_rules`). Un geste exige le droit d'écrire du moment où il est demandé. Une fenêtre qui consulte voit les règles sans pouvoir les changer.

## Capacité et garantie : deux choses distinctes

- **Capacité US39** (`HostCapability`) : mode persistant, propriétaire présent, client écrivain, même profil. Sans elle, rien n'est réservé ni lancé et la raison est donnée (`Block`).
- **Garantie d'admission** (`Admission::Guaranteed`) : l'hôte admet une exécution par clé de créneau idempotente et sait dire après coup si la clé a été admise (`Host::lookup`).

Pour armer une échéance, le service exige la valeur entière `1` pour `startAdmissionProtocol`, `scheduledTurnProtocol` et `stopTurnProtocol`. Ces trois annonces couvrent le départ unique, la preuve du premier message et l’arrêt de ce seul tour. Une annonce manquante ou inconnue interdit toute réservation. Le service peut encore afficher le registre existant et la raison du refus. Une nouvelle installation reste en mode brouillon.

Avant l’envoi, `UpstreamHost` vérifie dans `harness_engines` que le moteur choisi dispose de l’isolation Kernel. Il envoie `harness_start` avec `idempotencyKey` et relit le reçu par `harness_start_admission`. Un moteur absent, ambigu ou natif ne reçoit aucune consigne.

### Une clé par créneau

La clé est `inser-rule:<règle>/<AAAAMMJJTHHMM>`, celle de l'occurrence réservée et synchronisée sur disque **avant** l'envoi. L'identifiant de tâche en est déduit, toujours le même. Un départ n'est jamais renvoyé. Seule la relecture de sa clé dit ce qu'il est devenu :

| Réponse de `harness_start_admission` | `Host::lookup` | Occurrence |
|---|---|---|
| `admitted: true`, `turnStarted: true` ou `state: "starting"` | `Admitted` | Reçu rattaché, exécution suivie |
| `admitted: true`, `turnStarted: false`, `state` parmi `failed`, `interrupted`, `deleted` | `Absent` | Close : la consigne n'a jamais atteint le moteur |
| `admitted: false`, clé réservée après `knownSinceMs` | `Absent` | Close |
| `admitted: false`, clé réservée avant `knownSinceMs` | `Unknown` | À vérifier |
| Toute autre réponse, ou aucune | `Unknown` | À vérifier |

Pendant qu'un départ sans réponse peut encore être en route (même Kernel), une clé absente ne prouve rien : seul un reçu tardif est rattaché. À la génération suivante, l'absence conclut.

Un créneau « à vérifier » suspend la règle. La réactiver est la décision de l'utilisateur : le créneau reste à vérifier, n'est jamais renvoyé et ne retient plus les suivants.

### Droits et dossier de travail

| Mode | Kernel | Dossier |
|---|---|---|
| Plan | `plan` | Le dossier du projet, en lecture |
| Auto | `auto` : modifie sans demander | Une copie Git. Sans copie possible, le départ est refusé avec sa raison |

La copie dépend de `harness_folder_kind` (`copy_refusal`) : possible si `kind` vaut `worktree`, ou si une session a déjà travaillé sur place (`reason: "in-place"`) et que le Kernel ajoute `worktreeOnRequest: true`. Un Kernel plus ancien n'envoie pas ce champ : il refuse la copie de tout projet déjà utilisé sur place. Chaque refus a sa phrase (pas de dépôt, pas de commit, déjà travaillé sur place, dossier disparu, raison inconnue).

La page fait la même lecture avant l'échéance (`harness_rule_refusal`), à l'enregistrement, au test et à l'activation d'une règle Auto. Un refus s'affiche sur la règle et referme la confirmation d'activation. Si la lecture échoue, la page le dit et n'empêche rien.

### Durée maximale

Le propriétaire du service vérifie les exécutions toutes les cinq secondes. Quand le travail atteint `max_minutes`, il appelle `harness_stop_turn` avec l’identifiant de la session, la séquence et l’horodatage de sa création, le numéro physique du tour et la séquence de son départ. Le Kernel vérifie encore ces identifiants au moment d’interrompre le travail. Sur une copie, ce geste exige le premier tour d’une commande admise par clé, sans sous-agent. L’attente d’une place ou d’un accord et la veille du poste sont exclues de la durée. Une réponse négative ne vaut jamais un arrêt pour dépassement. Aucun arrêt général ne prend le relais.

Sur un Kernel qui annonce le motif de durée, la fin du premier tour doit indiquer une interruption et le diagnostic exact de dépassement. Le suivi peut donc retrouver le motif même après la perte de l’accusé. Une fin naturelle conserve son résultat. Un arrêt manuel intervenu avant la demande automatique garde son motif. Sur le protocole précédent, seule une demande acceptée suivie d’une fin interrompue permet d’attribuer l’arrêt à la limite.

La limite mesure le travail observé. Le suivi intervient périodiquement et l’arrêt attend la clôture du tour. Sur le pilote ACP du Kernel, la demande peut maintenant interrompre l’attente après l’envoi de la consigne, même si aucune réponse du moteur n’est arrivée. Les phases de démarrage du processus et de sélection de modèle conservent leurs propres délais. Un coût non mesuré reste inconnu.

Le suivi confronte le reçu du créneau aux événements du journal. `session.start_admitted` marque le traitement de la consigne initiale. `session.start_no_turn` indique qu’elle s’est terminée sans lancer de tour. Un message manuel ultérieur peut donc avoir le numéro 1 sans appartenir à la règle. Ses cartes, ses questions et ses frais ne comptent pas pour l’échéance. Le coût reste inconnu si un relevé du tour est sans prix.

## Fichiers

Dans `<profil>.service/schedules/`, dossier `0700`, fichiers `0600`, jamais dans le profil :

| Chemin | Rôle |
|---|---|
| `registry.json` | Format et profil propriétaire. Un autre profil est refusé. |
| `schedule.lock` | Verrou exclusif de l'unique écrivain. |
| `rules/<id>.json` | Règle, versions immuables, compteurs. Remplacement atomique. |
| `slots/<id>/<AAAAMMJJTHHMM>.json` | Une occurrence. Créée par un lien atomique : un créneau déjà pris n'est jamais réservé deux fois. |
| `journal.jsonl` | Explication de chaque décision, en ajout. Au-delà de 4 Mio, le précédent est gardé dans `journal.1.jsonl`. |
| `engine.json` | Instant du dernier réveil. |

## Décisions proposées

- Une occurrence est unique par règle et **créneau civil** (`nuit/20261025T0230`), quelle que soit la version ou le nombre de réveils.
- Heure absente au printemps : omise et consignée au moment du saut. Heure double à l'automne : seule la première part. Ces règles sont expliquées avant l'activation.
- Créneau manqué hors service (plus de 2 minutes après l'échéance) : sauté, sans rattrapage. Au-delà de 48 créneaux, un résumé.
- Créneau qui chevauche une exécution active : sauté, jamais mis en file.
- Réserver avant d'admettre, puis rattacher le reçu. Après une coupure, chaque réservation sans reçu est relue auprès de l'hôte : admission prouvée rattachée, absence prouvée close, sinon « à vérifier » et règle suspendue. Rien n'est jamais renvoyé.
- Trois échecs consécutifs (ou moins si le service est plus strict) suspendent la règle. Plafonds par jour (créneau sauté), au total et de coût (suspension).
- Modifier crée une version et ne lève jamais une pause. Activer exige d'avoir vu la dernière version ; aucun créneau antérieur ne part.
- Droits limités : mode Plan ou Auto (voir plus haut), jamais Yolo. Le moteur ne répond à aucune demande d'accord.
- Migration : les anciennes planifications sont présentées désactivées. Leur reprise est volontaire et produit une règle suspendue.

## Dans le propriétaire du service

```
Fenetre -> Host::rules -> Scheduler -> registre (schedules/)
                             |
Reveil (30 s au plus) -------+
                             +-> harness_engines -> harness_start (cle) -> Kernel
                             +-> harness_start_admission + journal -----> Kernel
                             +-> preuve absente ou perimee -> aucun arret
                             +-> duree depassee et tour identifie
                                   +-> harness_stop_turn ---------------> Kernel
```

- Un départ compte comme une commande en cours : l'arrêt du service l'attend, et une décision d'arrêt prise avant lui est relue. Il n'est pas consigné dans `owner.json`, le registre des règles garde déjà sa réservation.
- Le registre est rendu avant `owner.lock` : la génération suivante l'ouvre aussitôt.
- Service arrêté, Mac en veille ou profil lié à la fenêtre : rien ne part, et les créneaux manqués ne sont pas rattrapés. La page dit l'état du service, lu sans rien lancer, et démarre sur place celui qui est arrêté.

## Retrouver le travail fait

- Une ligne d'historique qui porte un reçu ouvre sa session. Supprimée, la page le dit sous la ligne.
- À chaque rattachement, la fenêtre lit le registre (`store/scheduled.rs`). La session d'une règle finie sans elle est non lue, une seule fois, et garde le nom de sa règle au catalogue : une icône la signale dans la liste.
- Une règle qui part pendant qu'Inser est ouvert entre dans la liste dès la première nouvelle de sa session.
- Un tour quitté en plein travail, que le service a fini, est non lu lui aussi (`CatalogEntry::awaited`).

Essai sur un vrai Kernel, moteur factice : `regles_sur_le_vrai_kernel` dans `service/tests/rules.rs` (ignoré par défaut, sa commande est en tête du test).

## Recette visuelle

Uniquement avec `--features automation`, `INSER_HARNESS=mock` et `INSER_MOCK_SCHEDULE=us40`. Réglages › Planifications montre alors le double : dossier temporaire neuf, horloge contrôlée au vendredi 26 mars 2027 à 12:00 (Paris), une semaine d'historique (accord en attente, arrêt de l'hôte, chevauchement, règle suspendue après trois échecs puis modifiée, ancienne planification reprise suspendue). L'ancien écran n'est pas chargé.

## Limites

- Fuseaux : table fermée (règles UE et US, fuseaux sans heure d'été courants). Un autre nom est refusé, jamais remplacé par l'heure de la machine.
- Après validation, les brouillons locaux restent en mémoire dans la fenêtre et le profil courants. Un aller-retour entre rubriques les retrouve. Ni la saisie non validée, ni les autorisations, ni une connexion ne sont reprises. La fermeture de la fenêtre ou une nouvelle génération du profil vide ces brouillons.
- Bash peut annoncer l’admission par clé pour un départ direct. Seul le service Kernel tient le registre des échéances. Une règle éditée comme brouillon local reste dans sa fenêtre, même si le service devient accessible pendant la saisie.
- Pour corriger une règle locale, utiliser « Reprendre le brouillon local » puis « Mettre à jour le brouillon ». L’identifiant reste fixe. Un second brouillon de même identifiant est refusé et sa saisie reste disponible.
- Les déclencheurs (US41) partagent `Host`, mais aucun service ne les fait partir : ils restent sur leur double.
- Le plafond de coût est comparé après chaque exécution. Il n'arrête pas celle qui le dépasse.
- Le coût affiché est celui que l'hôte rapporte ; inconnu, il n'est pas inventé.
