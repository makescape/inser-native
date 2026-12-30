# Étude · Passer au vert sur Mac et solder la dette

[Spécification](spec.md) · [Plan du lot](plan.md) · [Contrats amont proposés](contracts/amont-orcharness.md) · [Comparatif du 15 décembre 2026](../../../reviews/2026-12-15-comparatif-agents.md)

## Sources

- `main` au commit `963e543`, relu le 17 décembre 2026. Les chemins cités ont été vérifiés dans ce commit.
- Bilan de campagne tenu hors du dépôt, dans le dossier de suivi OpenTrack : tableau des preuves par ticket, reprise du 17 décembre, commentaires Windows prêts. Les décomptes du comparatif (18 🟢, 9 🟡, 2 🔴) et des tickets (43 🟢, 18 🟡, 1 🔴) viennent de ce bilan. Ils n’ont pas été recalculés ici.
- Contrat client figé d’orcharness `v0.6.1` (`packages/harness-client/src/contract.ts`), relu dans ce même dossier de suivi.

## Observations vérifiées dans le code

| Sujet | Constat | Où |
|---|---|---|
| Multi-dépôt | La négociation `extraDirectoriesProtocol` 1 existe. `review_names_roots` renvoie toujours `false` : aucune annonce ne rattache carte, diff, réponse ou publication à une racine. | [contract.rs](../../../../crates/inser-agents/src/harness/contract.rs#L1011-L1064), [docs/racines-session.md](../../../racines-session.md) |
| Ancien chemin | `FileChange` n’a pas de champ `old_path`. Un fichier venu du harness reçoit `old_path: None`. La comparaison Git locale, elle, le connaît. | [contract.rs](../../../../crates/inser-agents/src/harness/contract.rs#L799-L807), [code_lines.rs](../../../../crates/inser-agents/src/review/code_lines.rs#L148-L176) |
| Annulation | `TurnTask` ne porte que `taskId` pour `harness_undo_turn`, `harness_redo_turn` et `harness_compact`. Inser n’émet aucun appel d’historique sur les paquets réels. | contrat `v0.6.1`, [docs/annuler-un-tour.md](../../../annuler-un-tour.md) |
| Libération | Le Kernel reçoit `taskId` seul. Le contrat attendu (jeton, garanties, reçu) est déjà décrit côté inser. | [docs/liberation-copie.md](../../../liberation-copie.md) |
| Reprise native | `HostResumeContract` décrit ce qu’un hôte devrait déclarer. Aucun hôte connu ne le déclare. | [resume.rs](../../../../crates/inser-agents/src/persist/imports/resume.rs) |
| Planification | `UpstreamHost` déclare l’admission idempotente indisponible. Seul le double strict la fournit. | [schedule.rs](../../../../crates/inser-core/src/harness/schedule.rs), [docs/regles-programmees.md](../../../regles-programmees.md) |
| Distance | Le seul transport de production est `Unavailable`. Le double et le banc n’existent qu’en test ou sous `automation`. | [attachment.rs](../../../../crates/inser-core/src/harness/attachment/mod.rs), [docs/rattachement-agents.md](../../../rattachement-agents.md) |
| Missions | `harness_mission_state` et `harness_mission_decide` figurent dans le contrat 0.6.1. `CLIENT_MISSION_FEATURES` n’est envoyé par aucune connexion. | [operator.rs](../../../../crates/inser-agents/src/review/missions/operator.rs#L29-L44) |
| Tickets et avis | Lecture GitHub par `gh api --method GET`, Linear par requêtes constantes. Avis système par `show_system_notification` hors `automation`. | [tickets.rs](../../../../crates/inser-core/src/backend/tickets.rs), [notifications.rs](../../../../crates/inser-app/src/notifications.rs) |
| Appareils | `SimctlAdapter` et `AdbAdapter` sont installés par inser-app. Marqueur `releasing_until` dans le registre. La documentation ne le décrit pas. | [devices.rs](../../../../crates/inser-core/src/backend/devices.rs), [ledger.rs](../../../../crates/inser-core/src/backend/devices/ledger.rs), [docs/appareils-virtuels.md](../../../appareils-virtuels.md) |
| Mise à jour | `swap.sh` garde un lien `.child.<pid>` quand un lanceur est en retard. `cleanup()` ne retire que `.part`, `.staging` et `.trash-*`. | [swap.sh](../../../../crates/inser-core/src/app_update/swap.sh#L351-L387), [mod.rs](../../../../crates/inser-core/src/app_update/mod.rs#L718-L736) |
| Tests fragiles | Les cinq tests visés existent. La garde contre un SIGKILL au démarrage n’est appliquée qu’à `project_actions_child_reaped_elsewhere_ends_signaled_with_a_diagnostic` (`KILLED_AT_START_ATTEMPTS = 5`). | [project_actions/tests.rs](../../../../crates/inser-core/src/backend/local_process/project_actions/tests.rs#L660-L691) |

## Constats de campagne non reproduits ici

- **Service (US65)** — Génération du propriétaire non publiée aux clients et lecteur qui continue après une reprise de propriété. Le service gère bien une génération et un jeton ([service.rs](../../../../crates/inser-core/src/harness/service.rs)). Le défaut de publication reste à reproduire par un test rouge avant toute correction.
- **Journal de publication (US50)** — `review::publication::journal` a échoué une fois sur deux passes d’inser-agents. La cause n’est pas identifiée.
- **Clippy (US50)** — 91 avertissements relevés sur int68. Le chiffre est à remesurer sur `963e543`.
- **Noms historiques (US67)** — 942 occurrences selon la campagne, 834 lignes par `rg -c -i termorcharness` le 17 décembre. La méthode de décompte doit être fixée dans l’inventaire.

## Arbitrages et hypothèses

- **Pas de déblocage par supposition.** Pour les US de catégorie b, inser garde sa logique fermée tant que l’hôte n’annonce pas la capacité. Un double qui l’annonce sert à prouver inser. Il ne vaut pas preuve réelle.
- **Une US amont par manque.** Chaque proposition de [contracts/amont-orcharness.md](contracts/amont-orcharness.md) suit la méthode du [plan commun](../plan.md#decision-harness) : cas en échec, capacité attendue, composants Kernel ou Bash, comportement d’un ancien client. Avant d’en rédiger une, vérifier qu’un chantier orcharness existant ne la couvre pas déjà, en particulier [DEV-TOAUTH-33](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-TOAUTH-33) pour les missions.
- **Ressources du propriétaire.** Certificat, comptes d’essai, second Mac, Xcode et SDK Android, autorisation des notifications : aucune n’est supposée disponible. Le code avance sur double, la clôture attend la ressource.
- **Échéance des appareils (US57).** Hypothèse : remplacer l’échéance en heure murale par une échéance relue contre une génération de démarrage de l’appareil, ou par un temps monotone tant que le processus vit. Le choix dépend du besoin de survivre à un redémarrage d’inser.
- **Délai de relecture du squash (US66).** Hypothèse : relecture toutes les 30 s et au retour du focus, à mesurer contre la limite de requêtes GitHub du compte.

<a id="transport-distant"></a>

## Transport distant (US62) · à trancher

| Option | Principe | Pour | Contre |
|---|---|---|---|
| A · inser | Le service d’inser, propriétaire du profil (US39), expose `inser.attach/1` sur un transport authentifié. | Le contrat existe déjà dans inser. Aucune attente amont. | Inser porte l’authentification réseau, la surface d’attaque et la gestion des clés. |
| B · orcharness | Orcharness sert un transport distant authentifié (AMONT-6). Inser se rattache comme client. | Un seul serveur pour tous les clients, y compris le futur mobile. Cohérent avec la piste « transport distant explicite » de la [compatibilité orcharness](../../compatibilite-orcharness/spec.md). | Dépend d’un chantier amont non planifié. |

Recommandation provisoire : B, parce que le mobile reporté réutilisera le même rattachement. La décision appartient au propriétaire. Tant qu’elle n’est pas prise, US62 reste en P2 sans tâche d’implémentation du transport.

## Ce que chaque catégorie peut débloquer

Projection, pas promesse. Elle suppose que chaque US se clôt sur sa preuve réelle.

```
Etat int68 : 18 verts sur 29
  |
  +-- a seul (US51, US52 clavier, US53)      -> 08 vert ; 13 et 17 restent partiels
  +-- c fourni (US55, US56, US57)            -> 05, 15, 18 verts
  |                                               (=> 22 verts au mieux sans amont)
  +-- b servi (US52, US54, US58, US59,       -> 02, 09, 12, 13, 17, 24 verts
  |            US60, US61)                        (=> 28 verts)
  +-- 28 (US62)                              -> utilisable sur Mac ; vert incertain
                                                  tant que le mobile est reporté
```

<a id="relecture-du-17-decembre"></a>

## Relecture du 17 décembre

Contrôle fait sur `main` au commit `6e0cd5d`, après la rédaction des US49 à US67.

- **Preuves par ticket** — Relecture critère par critère des 62 tickets de bureau, à partir du journal de campagne, de son tableau de preuves et du code : 6 verts, 46 partiels, 10 rouges. Le décompte de campagne (43 verts) comptait comme « réel » la vraie application pilotée à l’écran, le plus souvent sur harness simulé. Dix parcours principaux n’existent pas sur un hôte réel : DEV-INS-29, 30, 43, 45, 56, 57, 64, 65, 68 et 72.
- **Suite de tests (US50)** — `INSER_HARNESS=mock cargo test --workspace --locked --no-fail-fast` : 4 098 réussis, 1 échec intermittent, 13 ignorés. La suite d’inser-agents relancée 26 fois en parallèle donne 6 passes rouges, et 0 sur 8 avec `--test-threads=1`. Les tests en cause tiennent tous à un verrou de fichier : trois tests `review::panel::squash::tests::squash_journal_*`, `review::terminals::project_actions::tests::project_actions_damaged_foreign_or_locked_log_is_never_overwritten` et `store::tests::view::attention_us36::attention_report_restaure_apres_redemarrage_et_mutation_concurrente`. Le SIGKILL des cinq tests d’inser-core et l’échec de `review::publication::journal`, visés par AC-50.1 et AC-50.2, n’ont pas été observés. Piste non vérifiée : le verrou posé par `Storage::guard` hérité par un enfant entre `fork` et `exec`.
- **Clippy** — 75 avertissements, 0 erreur (91 relevés sur int68).
- **Ressources** — Une identité Developer ID Application valide est présente dans le trousseau du Mac de développement. Xcode et des simulateurs iOS sont installés. Le SDK Android est dans `/opt/homebrew/share/android-commandlinetools`, hors `PATH`.
- **Mobile** — Le mobile forme un lot à part dans OpenTrack (parent DEV-INS-69, enfants DEV-INS-73 à 82). Aucune US de ce lot ne porte de critère mobile.

<a id="decisions-du-18-decembre"></a>

## Décisions du 18 décembre

Sujets arrêtés après trois revues négatives, puis repris sur une conception réduite. Le choix est délégué par le propriétaire au coordinateur du run. Le critère concerné est réécrit dans la [spécification](spec.md) quand le changement entre dans `main`.

| US | Décision retenue | Ce qui est abandonné |
|---|---|---|
| US51 | Découpage : relais dans le fil existant par la file de messages d’abord ; nouveau fil et compte sous Bash après un contrat amont | Prouver côté client qu’un départ perdu n’a pas eu lieu |
| US53 | Signal sans état : la ligne d’une action « à la création » dit qu’elle n’a jamais été lancée pour la session, lu dans le journal existant | Registre d’intentions entre instances |
| US54 | Libération réversible côté harness : déplacer la copie, la restaurer, la purger seulement sur demande | Énumérer tous les états Git qui portent du contenu |
| US57 | « Libérer » ne touche jamais à l’appareil ; « Éteindre » est un geste distinct et confirmé, pour les simulateurs iOS seulement | Prouver qui a démarré l’appareil ; éteindre un émulateur Android par `adb`, qui vise un port réattribuable |
| US65 | La relecture obligatoire se décide chez le propriétaire du service ; « Relancer » ouvre Réglages | Gardes par appelant, relance avec attente |
| US66 | Tête relue au retour du focus et sur demande, au plus toutes les 30 s | Minuteur de relecture |
| US75 | En tête détachée, proposer « Lier la PR de cette branche » | Suggestion automatique déduite de la lignée |
| US79 | Masquer chaque champ qui coupe la vue, sans juger s’il est visible ; un bouton masque un cadre entier | Recalculer la visibilité depuis les styles |
| US86 | Titre de session sur une ligne, projet et suffixe sur la suivante | Répartir une seule ligne |
| US89 | Voie relative : commande affichée seule, avec le dossier d’où la lancer | Préfixe `cd` dans la commande |
| US90 | La provenance voyage avec le message dans le harness | Journal d’étiquettes tenu par inser |

## Hors périmètre

- Lecture GitHub anonyme : volontairement absente, une identité reste requise.
- Défaut de `mcp-app-desktop` qui retire « Voir » des noms accessibles : outil de test, hors inser.
- Windows et mobile : recensés dans la [spécification](spec.md#windows-standby), sans US active.
