# Fusion en squash depuis la fiche de session

[Spécification](features/parite-agents/003-github/spec.md#us17) · [Contrat](features/parite-agents/003-github/contracts/github.md#us17) · [Recette](features/parite-agents/003-github/quickstart.md#us17)

Dans la fiche, choisir **Fusionner sur GitHub** ouvre un récapitulatif. **Appliquer au projet** copie des fichiers dans le dossier du projet et laisse GitHub inchangé.

1. Vérifier le dépôt, le numéro de PR et le compte. Relire la branche cible, sa révision, la branche source et sa tête, le nombre de commits, la méthode et le message proposé. Les boutons sont accessibles avec Tab puis Entrée ou Espace. Abandonner ferme l’aperçu.
2. **Confirmer le squash sur GitHub** autorise cette opération pour le profil, la session et les versions présentés. L’accord expire au bout de 15 minutes. À l’échéance, le récapitulatif ouvert l’indique de lui-même : la confirmation est désactivée, le motif « Récapitulatif expiré » est affiché et « Relire un nouveau récapitulatif » est proposé. Rien n’est lu ni envoyé à ce moment ; l’envoi garde son propre contrôle de l’échéance. Inser relit les règles, les droits, les avis, les discussions, les contrôles requis et la fusionnabilité avant de transmettre une requête. En cas de divergence ou de règle inconnue, actualiser la fiche et vérifier le motif.
3. Vérifier le reçu. Une fusion confirmée présente le commit et l’état de la branche source. Inser ne demande ni contournement administrateur ni suppression de branche. Une inscription en file indique une position et reste en attente.

## Pendant que le récapitulatif est ouvert

Le récapitulatif relit la tête de la pull request à deux moments seulement : quand la fenêtre d’Inser reprend le focus, et sur **Relire la tête**. Aucun minuteur ne lit GitHub. Une relecture est une seule requête `GET repos/{propriétaire}/{dépôt}/pulls/{numéro}`, qui vérifie le dépôt et le numéro de la PR, puis compare sa tête, ses branches et son état au récapitulatif. Elle n’écrit rien et ne remplace pas la vérification complète faite avant l’envoi.

- **Rythme** : une relecture en cours au plus, et 30 secondes au moins entre deux relectures, focus et bouton confondus. Un clic trop tôt ne lit rien et indique l’heure de la prochaine relecture possible. Un retour du focus trop tôt ne lit rien et n’affiche rien.
- **Quota GitHub** : si GitHub demande d’attendre (`Retry-After`, ou remise à zéro d’un quota épuisé, dernier crédit compris), ce récapitulatif attend jusque-là, compté depuis la réception de la réponse et plafonné à une heure. Un refus de quota sans échéance impose une minute. Cette attente n’est partagée ni avec le suivi de la CI, ni avec un autre récapitulatif, ni avec une autre fenêtre.
- **États**, par priorité : **expiré** (inchangé, voir plus haut), **périmé** (la tête a changé, ou la PR a été fermée, fusionnée, passée en brouillon ou a changé de branche), **non vérifié** (la relecture n’a pas abouti, avec son motif), **vérifié** (tête inchangée, avec l’heure de la relecture).
- **Périmé** : la confirmation est désactivée, et refusée aussi si elle est demandée autrement. **Relire un nouveau récapitulatif** relit la pull request liée, ferme ce récapitulatif et ouvre le suivant. Une panne ultérieure n’efface jamais un récapitulatif périmé.
- **Non vérifié** : la confirmation reste possible. Inser relit la PR avant l’envoi et GitHub refuse une autre tête (`sha` attendu, refus 409).
- La réponse d’une relecture ne vaut que pour le récapitulatif qui l’a demandée. Elle est ignorée après **Annuler**, un nouveau récapitulatif, la confirmation, ou un changement de session ou de lien.

Le texte et son bouton sont sur la ligne fixe du bas du récapitulatif, hors de la zone qui défile, comme le motif d’expiration.

## Titre et message du squash

Le titre du squash est affiché en entier, sur plusieurs lignes si nécessaire, et son nom accessible le contient en entier. Avant l’aperçu, Inser remplace les retours à la ligne par des espaces et retire les caractères de contrôle et les marques bidirectionnelles venus de GitHub. Le titre affiché dans le récapitulatif est celui qui est envoyé à GitHub. Inser ne le coupe jamais.

- **Borne d’Inser pour le titre** : 1 024 caractères, « (#N) » compris (`TITLE_CHARS`). C’est une borne de bon sens propre à Inser, pas la limite de GitHub, qui accepte des titres d’au moins 300 caractères. Au-delà, le récapitulatif est refusé avec la longueur du titre et la borne. Raccourcir alors le titre de la pull request.
- **Borne d’Inser pour le corps** : 4 000 caractères (`BODY_CHARS`). Au-delà, le récapitulatif est refusé avec un motif propre au message. Raccourcir alors la description de la pull request.
- **Limite de GitHub** : si GitHub refuse le titre au moment de la fusion, le motif reprend son message d’erreur sur une ligne, sans caractères de contrôle ni marques bidirectionnelles, limité à 200 caractères. Inser n’envoie qu’une requête et ne réessaie pas avec un titre modifié.

Sur GitLab, les mêmes gardes s’appliquent et le projet peut ajouter un second commit : voir [GitLab à côté de GitHub](forges.md).

## Ce que GitHub garantit

Pour une fusion directe sur github.com, le transport emploie la [route de fusion GitHub](https://docs.github.com/en/rest/pulls/pulls#merge-a-pull-request) avec `merge_method=squash` et le `sha` de la tête. GitHub peut faire avancer la cible après la dernière lecture. Si les règles imposent une base immuable, Inser bloque l’envoi. Le reçu conserve le véritable parent du commit après relecture. Le transport refuse une file obligatoire lorsque le serveur ne garantit pas ensemble la tête et le squash. Dans ce cas, consulter la file sur GitHub.

La commande requiert un Kernel connecté en écriture, un profil identifié, un lien frais, un stockage durable et les droits de l’utilisateur GitHub. Si la tête de la branche a changé depuis la lecture de la PR liée (commits ajoutés ou retour forcé à un commit antérieur), Inser relit la PR liée puis ouvre le récapitulatif sur la nouvelle tête. Si GitHub montre encore l’ancienne, il le dit sans présumer du sens du changement et propose « Relire un nouveau récapitulatif ». Les contrôles absents ou incomplets, les accès insuffisants à la protection et les règles non prises en charge entraînent un refus explicite.

## Dépôt privé sans règles, et sans CI

GitHub n’offre pas de règles de branche aux dépôts privés gratuits. La fusion y reste possible quand le dépôt se dit privé et que GitHub répond, mot pour mot, « Upgrade to GitHub Pro or make this repository public to enable this feature. » Tout autre refus arrête la fusion. Le récapitulatif dit qu’aucune règle ne protège la branche.

Rien d’autre que les contrôles ne retient alors une PR cassée. Inser demande donc davantage :

| Ce qu’Inser lit | Dépôt privé sans règles | Règles lisibles |
|---|---|---|
| Contrôles verts, toutes les exécutions lues | fusion possible | selon les règles |
| Un workflow n’a pas démarré | arrêt, le fichier est nommé | fusion possible, le récapitulatif le nomme |
| La dernière exécution d’un workflow n’est pas terminée, même si un autre contrôle est vert | attente, le fichier est nommé | selon les règles |
| Exécutions illisibles, ou plus de cent sur la tête | arrêt | fusion possible, le récapitulatif le dit |
| Aucun contrôle, statut, exécution ni workflow | fusion possible : « Aucun contrôle ne tourne sur ce dépôt : rien n’a vérifié ce code. » | arrêt, contrôles inconnus |
| Des workflows, mais aucun n’a tourné sur cette tête | arrêt | arrêt, contrôles inconnus |

Ce que dit le récapitulatif fait partie de l’accord. Si cela change avant la confirmation, par exemple parce qu’une CI apparaît, rien ne part et un nouveau récapitulatif est demandé. Une CI externe qui n’a encore rien posé sur la tête reste invisible.

## Après une interruption

Le journal local verrouille la PR pour le profil et inscrit l’envoi avant le premier effet. Si la réponse manque ou si l’enregistrement du résultat échoue, rouvrir la PR et choisir **Relire la pull request**. Cette commande effectue seulement une lecture. Une issue incertaine suspend tout nouvel envoi. Un reçu illisible demande une vérification sur GitHub.

Le modèle de décision, la garde HTTP et la relecture légère (`SquashForge::read_head`) se trouvent dans `crates/inser-core/src/session_panel/pr_ci/squash.rs` et `squash/github.rs`. Le rythme et les états de la relecture de tête (`HeadCheck`) sont dans `crates/inser-agents/src/review/panel/squash.rs`. Le journal appartient à `crates/inser-agents/src/review/panel/squash/journal.rs`. Les contrôles et les boutons de la fiche sont dans `crates/inser-agents-shell/src/session_panel/pr_ci/squash.rs`.

## Recette isolée

Les tests unitaires emploient des transports locaux.

```sh
INSER_HARNESS=mock cargo test --offline --locked -p inser-core -p inser-agents -p inser-agents-shell --lib -- squash us17
```

Dans une compilation `automation`, le double de trois commits nécessite `INSER_HARNESS=mock`, `INSER_RECETTE_SQUASH=us17`, un profil jetable et une forge de lecture simulée cohérente avec `acme/app#12`. La variable `INSER_RECETTE_SQUASH_SCENARIO` permet de jouer `lost`, `moved`, `forbidden` et `queue`. Le double de file sait garantir la tête et le squash. Un reçu peut être relu après relance. La forge simulée en mémoire repart de son état initial à chaque nouveau processus.
