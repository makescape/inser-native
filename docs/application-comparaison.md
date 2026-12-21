# Appliquer une solution et conserver les autres (US32)

Retenir un essai d'une comparaison (US30, preuves US31), relire son diff, puis l'appliquer au
projet par une seconde décision. Les autres essais restent intacts et consultables. Aucun commit,
aucun push, aucune suppression de copie.

## Trois décisions distinctes

| Étape | Effet | Code |
| --- | --- | --- |
| Retenir un favori | Réversible. N'écrit rien dans le projet. Retire l'aperçu figé (la confirmation précédente est invalidée). | `ComparisonApply::select`, `ChoiceFile::select` |
| Relire | Relit le diff de la copie (`harness_changes`) et le projet cible, puis fige l'aperçu : copie, point de sauvegarde (version du diff), base prouvée, empreinte du projet, test. | `ComparisonApply::preview`, `FrozenPreview` |
| Appliquer localement | Relit tout. Le moindre écart invalide la confirmation et exige une nouvelle revue. Sans garantie de l'hôte, rien ne part. Sinon l'intention est écrite avant l'appel. | `ComparisonApply::confirm` |

- **Garde en concurrence** — chaque sélection incrémente `revision`. Une fenêtre qui choisit sur un état qu'elle n'a pas vu est refusée (« Le favori a changé dans une autre fenêtre »). Deux fenêtres lisent le même fichier et se redessinent ensemble.
- **Lectures tardives** — une revue revenue après un changement de favori n'est pas figée. Une confirmation dont la relecture voit un autre favori, une autre version du diff, un autre état du projet (révision, fichiers non commités, contenu) ou un essai actif est invalidée et les écarts sont listés.
- **Projet incompatible** — projet hors de la base commune, ou fichiers du diff modifiés sans commit dans le projet : bloqué, même après une nouvelle revue.
- **Double confirmation** — une seule étape à la fois par groupe ; un aperçu appliqué ne se réapplique jamais (`AlreadyApplied`).
- **Annulation** — possible pendant la relecture d'avant l'envoi (rien ne part). Après l'envoi, le résultat est enregistré.
- **Réponse perdue ou arrêt pendant l'envoi** — le reçu reste `uncertain` (ou `sending`). Rien ne repart, ni pour cet essai ni pour un autre, tant que le reçu de l'hôte et les fichiers du projet n'ont pas été confrontés. La vérification part seule à la réouverture du groupe, une fois, et « Vérifier fichiers et reçu » la relance. Reçu trouvé : appliquée. Aucun reçu et projet inchangé : non appliquée, nouvelle revue exigée. Sinon : toujours incertain, le diff de l'essai est proposé. Aucune variante n'est nettoyée.

## Persistance

- Clé `inser.agents.comparisonChoice.<profil>.<groupe>`, version `1`, distincte du groupe d'US30 et des preuves d'US31, jamais réécrits ici.
- Contenu : favori (tentative, tâche, variante), `revision`, aperçu figé, et toutes les applications (`applyId`, aperçu, version, fichiers, état du projet avant, état `sending`/`applied`/`refused`/`uncertain`/`notApplied`, reçu de l'hôte, raison). Jamais effacées : l'état de réconciliation reste par essai.
- Chaque écriture relit le fichier sous verrou et n'écrit que si quelque chose a changé. Un fichier plus récent reste en lecture seule ; un fichier illisible ou incohérent (autre groupe, autre profil, tâche différente) n'est jamais remplacé. Les champs inconnus sont conservés.

## Contrat exigé de l'hôte

`review/actions/apply_host.rs`, trait `ApplyHost` :

- `guarantee()` : `Conditional` ou `Absent(raison)`.
- `read_target(repo)` : révision, fichiers non commités, empreinte de leur contenu.
- `apply({applyId, groupId, attemptId, taskId, copyRoot, diffVersion, files, target})` : écrit **ce** diff relu dans **ce** projet relu, refuse si la version de la copie ou l'empreinte du projet a changé, et rend le même reçu pour une même clé sans réécrire.
- `receipt(applyId)` : le reçu de la clé, ou rien si l'hôte ne l'a jamais appliquée.

### Kernel de référence : bloqué, raison et diff

Sur les paquets 0.6.1 et 0.6.8 (constat du coordinateur) : chaque essai d'US30 est une session `inPlace=true` sur sa propre copie (worktree Git détaché hors du projet). `harness_apply_changes` (`host/src/rpc.rs:473-475`) ne prend que `{taskId}` et `core/src/harness/apply.rs:242-253` refuse une session `inPlace` (« this session already works in its folder »). Il ne connaît ni le projet relu, ni la version du diff, ni une clé d'idempotence, et n'offre aucune lecture de reçu par clé. L'hôte ne garantit donc pas la cible relue.

- `KernelApply` rend `Absent` : le panneau affiche la raison (`choice-guarantee`) et « Ouvrir le diff de … » ; « Appliquer … localement » reste désactivé ; aucune intention n'est écrite et aucune méthode n'est appelée.
- L'action historique « Appliquer au projet » d'un essai comparé est bloquée avant tout appel (`ReviewActions::can_confirm`, `comparison_trial_refusal`), même avant la relecture du dossier de la session. Les sessions ordinaires gardent leur chemin inchangé.
- Aucun `git apply` local ne remplace l'hôte.

**Maître de la garantie** : l'hôte (Kernel), seul à écrire dans le projet et à tenir le journal. **Reçu attendu** : `{applyId, files, targetAfter: {revision, dirty, digest}}`.

**Écart amont minimal** : accepter, pour une tâche `inPlace` dont le dossier diffère du projet cible, une application conditionnelle `{taskId, applyId, expectedCheckpoint, target: {repo, head, dirtyDigest}}`, idempotente par `applyId`, avec des refus distincts (`checkpoint_changed`, `target_changed`, `conflict`), et une lecture `harness_apply_receipt {applyId}`. La capacité doit être annoncée séparément ; Inser ne la suppose jamais.

### Double explicite

`DoubleApply` (en mémoire, harness simulé et `INSER_COMPARISON_DOUBLE=fixture` exigés) : application conditionnelle et idempotente, refus imposé, perte de la réponse avant ou après l'effet, reçu illisible. Sur la fixture d'US30, il est créé automatiquement à partir de l'état du projet simulé.

## Vue

- Tableau des preuves (`session_panes/evidence.rs`) : « Retenir comme favori » par colonne (`evidence-favorite`, sélectionné : « Favori »), état d'application de l'essai (`evidence-applied`), et le panneau « Choisir et appliquer » (`review_actions/choice.rs`) sous les colonnes.
- Onglet Changements d'un essai comparé : son statut (`review-comparison`) et « Ouvrir la comparaison » (`review-comparison-open`) ; « Appliquer au projet » n'est pas proposé.

## Fixture du coordinateur

Même fixture qu'US30 et US31 : application compilée avec `--features automation`, harness simulé, `INSER_COMPARISON_DOUBLE=fixture`.

1. Lancer trois essais sur `C:/Projets/inser`, « Comparer les preuves ».
2. Fenêtre 1 : `evidence-favorite` de A, puis `choice-review`. Ouvrir une seconde fenêtre : le favori A y est sélectionné. Y choisir B : la fenêtre 1 montre B, la revue de A a disparu.
3. `choice-review` (revue de B) : `choice-preview-copy`, `choice-preview-checkpoint`, `choice-preview-target`, `choice-preview-files`, `choice-preview-check` (sur la fixture, le test simulé de B est échoué : avertissement), `choice-preview-others`.
4. Écart : faire avancer la copie de B (un tour dans son volet), puis `choice-confirm` → `choice-drifts` et `choice-notice`, nouvelle revue exigée.
5. Nouvelle revue puis `choice-confirm` : `choice-notice` (succès, sans commit ni push), `choice-receipt`, `evidence-applied` sur B seulement, `choice-other` pour A et C.
6. Langues EN puis FR.
7. Accusé coupé et reprise : non déclenchables depuis la fixture (pas d'injection de panne) ; couverts par `us32_vue_favori_deux_fenetres_ancien_apercu_refuse_application_et_accuse_coupe`. Hôte réel : sur un paquet réel, le panneau affiche `choice-guarantee` et `choice-open-diff` ; rendu couvert par `us32_vue_hote_reel_raison_claire_et_diff_sans_application`.
