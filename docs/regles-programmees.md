# Règles programmées (US40)

[Spécification](features/parite-agents/007-services/spec.md#us40) · [Contrat](features/parite-agents/007-services/contracts/services.md#us40) · [Recette](features/parite-agents/007-services/quickstart.md#us40)

Une règle programmée lance une vérification récurrente bornée, à des heures murales d'un fuseau IANA. Elle remplace, sans les réactiver, les planifications de l'ancien écran (`harness_schedules*`, méthodes retirées).

## Qui possède quoi

| Élément | Propriétaire | Code |
|---|---|---|
| Registre des règles, versions, occurrences, journal | Le service du profil (US39), jamais la fenêtre | `inser_core::harness::schedule` |
| Mise en mots, bilan de migration | Logique cliente | `inser_agents::settings::schedules::rules` |
| Page « Règles programmées » | Interface GPUI | `inser_agents_settings::pages::schedules::rules` |

Une fenêtre lit le registre par `read_snapshot`, sans verrou ni écriture. Un seul `Scheduler` l'écrit (verrou `schedule.lock`).

## Capacité et garantie : deux choses distinctes

- **Capacité US39** (`HostCapability`) : mode persistant, propriétaire présent, client écrivain, même profil. Sans elle, rien n'est réservé ni lancé et la raison est donnée (`Block`).
- **Garantie d'admission** (`Admission::Guaranteed`) : l'hôte admet une exécution par clé de créneau idempotente et sait dire après coup si la clé a été admise (`Host::lookup`).

Le service réel n'offre aucun appel d'admission idempotente aujourd'hui. `UpstreamHost` rapporte donc la capacité US39 telle quelle, déclare l'admission indisponible, et refuse sans effet. Aucun nouveau RPC n'est promis ici. Seul le double strict (`schedule::double`, compilé pour les essais et avec `automation`) fournit la garantie.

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
- Droits limités : mode Plan ou Auto, jamais Yolo. Le moteur ne répond à aucune demande d'accord.
- Migration : les anciennes planifications sont présentées désactivées. Leur reprise est volontaire et produit une règle suspendue.

## Raccordement prévu (coordinateur)

Le propriétaire du service (`service/owner.rs`, hors de ce lot) pourra :

1. ouvrir `Scheduler::open(service_dir.join("schedules"), profil, hôte, SystemClock, ServiceLimits::default())` ;
2. appeler `tick()` à chaque réveil, puis se rendormir jusqu'à `next_wake()` ;
3. rapporter `observe` et `finish` d'après le journal du Kernel.

L'hôte réel doit d'abord offrir une admission idempotente vérifiable. Tant que ce n'est pas le cas, `UpstreamHost` refuse et la page le dit.

## Recette visuelle

Uniquement avec `--features automation`, `INSER_HARNESS=mock` et `INSER_MOCK_SCHEDULE=us40`. Réglages › Planifications montre alors le double : dossier temporaire neuf, horloge contrôlée au vendredi 26 mars 2027 à 12:00 (Paris), une semaine d'historique (accord en attente, arrêt de l'hôte, chevauchement, règle suspendue après trois échecs puis modifiée, ancienne planification reprise suspendue). L'ancien écran n'est pas chargé.

## Limites

- Fuseaux : table fermée (règles UE et US, fuseaux sans heure d'été courants). Un autre nom est refusé, jamais remplacé par l'heure de la machine.
- Sans console (cas réel), les brouillons restent dans la fenêtre et ne sont pas envoyés.
- Le coût affiché est celui que l'hôte rapporte ; inconnu, il n'est pas inventé.
