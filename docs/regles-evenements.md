# Déclencheurs d'événements (US41)

[Spécification](features/parite-agents/007-services/spec.md#us41) · [Contrat](features/parite-agents/007-services/contracts/services.md#us41) · [Recette](features/parite-agents/007-services/quickstart.md#us41) · [Règles programmées (US40)](regles-programmees.md)

Une règle événementielle prépare le bon travail **une seule fois** à partir d'un événement GitHub, Linear, Slack ou d'un webhook générique vérifié. Le mode initial prépare un **brouillon** (aucune session). L'exécution bornée exige une activation distincte.

## Qui possède quoi

| Élément | Propriétaire | Code |
|---|---|---|
| Sources, règles, livraisons, journal ; adaptateurs, filtre, déduplication, étapes, reprise | Le service du profil (US39), jamais la fenêtre | `inser_core::harness::triggers` |
| Mise en mots (motifs, états, aperçu expurgé, historique) et formulaire d'une version | Logique cliente | `inser_agents::settings::schedules::triggers` |
| Panneau de simulation et éditeur de règles (recette visuelle seulement) | Interface GPUI | `inser_agents_settings::pages::schedules::triggers` |

L'admission d'une exécution reprend le contrat US40 sans le modifier : `schedule::Host` (capacité, `admit`, `lookup`), `schedule::check`, `UpstreamHost`. Un seul `Dispatcher` écrit le registre (verrou `triggers.lock`) ; une fenêtre le lit par `read_snapshot`.

## Deux garanties du fournisseur, deux effets

Le port typé `Provider` dit ce que le connecteur **prouve** pour une source ; le secret n'en sort jamais.

- **Identité** (signature vérifiable) : sans preuve, l'événement est refusé sans être lu (`Unverifiable`).
- **Livraison** (identifiant stable d'une répétition à l'autre) : sans preuve, ou sans identifiant dans l'événement, le parcours est limité au brouillon et à la revue manuelle (`Held::NoStableId`) ; la déduplication se fait alors sur l'empreinte du contenu retenu.

`UpstreamProvider` (production) ne relie aucun connecteur : il ne prouve rien, toute livraison est refusée, `allow_runs` aussi. Aucune connexion, aucun webhook réel, aucune publication vers une source. Seul le double déterministe (`triggers::double`, essais et `automation`) prouve les garanties.

## Adaptateurs

| Connecteur | Signature HMAC-SHA256 | Message signé | Livraison | Types visables |
|---|---|---|---|---|
| GitHub | `X-Hub-Signature-256: sha256=…` | corps | `X-GitHub-Delivery` | `workflow_run.completed`, `pull_request.opened`, `pull_request.closed`, `issues.opened` |
| Linear | `Linear-Signature` | corps | `Linear-Delivery` | `Issue.create`, `Issue.update`, `Comment.create` |
| Slack | `X-Slack-Signature: v0=…` | `v0:{X-Slack-Request-Timestamp}:{corps}` | `event_id` | `app_mention`, `message` |
| Webhook | `X-Inser-Signature: sha256=…` | `{X-Inser-Timestamp}.{corps}` | `id` (facultatif) | libres `[A-Za-z0-9._-]` ; `specversion` doit valoir `"1"` |

## Examen d'une livraison, dans l'ordre

1. Bornes : corps ≤ 64 Kio, 32 en-têtes de 1 Kio au plus → `TooLarge`.
2. Installation explicitement reliée pour ce connecteur → sinon `UnknownOrigin` ; source révoquée → `Revoked`.
3. Identité prouvée et signature acceptée par le fournisseur → sinon `Unverifiable`. Rien n'est lu du corps avant.
4. Schéma, version, type → `Invalid`, `UnsupportedVersion`, `UnexpectedType`.
5. Ancienneté : plus de 15 min, ou plus de 5 min en avance (instant de l'événement et de signature) → `Stale`.
6. Boucle : identité d'Inser sur la source (`self_actor`) ou marque `inser-trigger:` (ajoutée à chaque consigne préparée) → `Loop`.
7. Règles actives de la source : type visé et filtre (`champ=valeur`, préfixe avec `*`) → sinon `OutOfScope`.

Un refus est consigné au journal avec son motif, le connecteur, le type s'il a été lu et une empreinte courte de livraison : **jamais de contenu**.

## Décisions

- Clé `règle/empreinte(connecteur, installation, livraison, règle)`. Enregistrement par lien atomique **avant** l'acquittement (`receive` → `Ok(Ack)`). Une même clé n'est jamais enregistrée deux fois : les répétitions incrémentent `repeats` et sont journalisées.
- Seuls les **champs admis** par la règle (8 au plus, valeurs ≤ 256 caractères) sont gardés, montrés et insérables (`{champ}`) dans la consigne.
- Mode brouillon : `Drafted` (consigne rendue), aucune session.
- Exécution autorisée (`allow_runs`, version vue, garanties prouvées, `schedule::check` sans blocage) : l'étape 1 est **réservée** puis admise par l'hôte. Chaque étape dépendante (2 au plus) part seulement après la **réussite avec reçu** de la précédente ; un échec, un refus, un effet inconnu ou une révocation les bloquent. Plafond quotidien atteint, hôte non garanti ou livraison instable : brouillon retenu, jamais une exécution.
- Modifier une règle crée une version et la remet en brouillon.
- Révocation prioritaire : les enregistrés sans décision sont annulés, les étapes en attente bloquées ; une étape réservée sans reçu reste à réconcilier.

## Définir et modifier une règle (FR-041)

L'utilisateur définit chaque version : nom, source (choisie parmi les sources reliées non révoquées, fixe ensuite), événements, filtre, champs admis, destination (projet absolu, consigne, moteur, Plan ou Auto), deux étapes dépendantes au plus et bornes (exécutions par jour 1-24, minutes 1-240, échecs avant suspension 1-10).

- Port typé : `Console::create(id, spec)` et `Console::edit(id, version_vue, spec)`, implémentés par `Dispatcher` et la console du double. Aucun autre fournisseur ne les offre : le vrai hôte reste inéligible.
- Formulaire pur : `TriggerDraft`, `new_trigger_draft`, `draft_of_trigger`, `trigger_spec_of` (même `validate` que le service), `parse_filter` (`champ=valeur` séparés par `;`, `*` final pour un préfixe), `allowed_events_text`, `allowed_fields_text`, `save_note`, `saved_text`.
- Création : toujours en **brouillons seulement**, version 1.
- Modification : refusée si la version vue n'est plus la dernière, si la source change, si la source est révoquée, si la règle est archivée ou si rien n'a changé. Une règle qui exécutait revient en brouillon ; une règle suspendue le reste. L'autorisation d'exécution vise la version relue (`allow_runs(id, version)`), toujours par une confirmation distincte.
- Tout refus précède la moindre écriture : ni règle, ni journal. Fermer l'éditeur (Annuler, Échap) n'envoie rien.

## Reprise après coupure

Avant toute nouvelle décision (`recover`, appelé aussi par la première `receive`) :

- enregistré sans décision : repris, sauf si la source est révoquée ou la règle arrêtée (annulé) ;
- étape réservée ou à vérifier : relue auprès de l'hôte. Admission prouvée : reçu rattaché. Absence prouvée : close. Inconnu : à vérifier, règle suspendue. **Rien n'est jamais renvoyé.**

## Fichiers

Dans `<profil>.service/triggers/`, dossier `0700`, fichiers `0600` : `registry.json` (format, profil), `triggers.lock`, `sources/<id>.json` (sans secret), `rules/<id>.json`, `deliveries/<règle>/<empreinte>.json`, `journal.jsonl` (rotation à 4 Mio).

## Recette visuelle

Uniquement avec `--features automation`, `INSER_HARNESS=mock` et `INSER_MOCK_SCHEDULE=us41`. Réglages › Planifications montre alors, sous les règles programmées, le panneau « Déclencheurs d'événements » sur le double : dossier temporaire neuf, horloge au mercredi 16 décembre 2026 à 10:00 (Paris), quatre sources, quatre règles et un historique (trois copies d'un échec GitHub, Linear, Slack, webhook sans identifiant, quatre refus, une exécution dont l'étape 1 échoue et la 2 reste bloquée, une coupure reprise). L'ancien écran n'est pas chargé.

Éditeur, dans la section « Règles événementielles » du même panneau :

1. Au repos, chaque règle reste lisible ; ses actions gardent leur ordre : « Autoriser l'exécution… » ou « Brouillons seulement », puis « Modifier » (`trigger-edit-<id>`, nom accessible « Edit <id> » / « Modifier <id> »). La dernière ligne « Nouvelle règle événementielle » (`triggers-add`) ouvre l'éditeur.
2. L'éditeur (`trigger-form`, groupe nommé « Nouvelle règle événementielle · brouillons seulement » ou « Modifier <id> · version <n> relue ») montre sous chaque champ les événements et champs autorisés de la source. La validation en direct apparaît en alerte (`trigger-form-invalid`) ou, si tout est valable, en note d'état (`trigger-form-note`).
3. « Enregistrer en brouillon » ou « Enregistrer la version » (`trigger-form-save`, inactif tant que la saisie est invalide) ; « Annuler » (`trigger-form-cancel`) ou Échap ferment sans effet. Le bilan apparaît dans `triggers-message`, un refus dans `agents-triggers-error`.

## Raccordement prévu (coordinateur)

Le propriétaire du service pourra ouvrir `Dispatcher::open(service_dir.join("triggers"), profil, fournisseur, hôte, SystemClock)`, appeler `recover()` au démarrage, passer chaque livraison à `receive` et n'acquitter la source qu'après `Ok`, puis rapporter `finish` d'après le journal du Kernel. Un vrai connecteur doit d'abord prouver identité et livraison stable ; un vrai point d'entrée et l'hôte doivent offrir l'admission idempotente vérifiable.

## Limites

- Pas de connecteur réel, d'installation ni de point d'entrée HTTP. L'éditeur de règles n'existe que sur le double (recette visuelle) ; hors de lui, aucune console n'est offerte et l'éditeur ne s'ouvre pas.
- Le filtre est saisi en texte (`champ=valeur ; …`) ; les étapes dépendantes sont deux champs d'une ligne.
- La boucle est reconnue par l'identité d'Inser déclarée sur la source et par la marque d'origine ; un tiers qui recopie un contenu sans la marque n'est pas détecté.
- Le webhook sans identifiant est dédupliqué sur son contenu retenu : deux événements réellement distincts mais identiques en tout seraient fusionnés (revue manuelle seulement).
