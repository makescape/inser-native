# Preuves de comparaison (US31)

Comparer les diffs, tests, durées et coûts des essais d'un groupe lancé par US30, sans gagnant automatique.
Logique locale dans Inser. Aucune commande de projet ni aucun tour ne sont lancés par cette fonction.

## Sources et invariants

| Donnée | Source | Règle |
| --- | --- | --- |
| Groupe, variantes, tentatives | `AgentsStore::comparison_group`, `ComparisonGroup::attempt_refs` (US30) | Jamais réécrit par US31. |
| Base | `Base.revision` du groupe, prouvée sur la copie avant l'admission | `Changes.base` (`task.created.base` du dépôt ombre) n'est **jamais** comparé ni associé au SHA Git. |
| Version du diff | `harness_changes` : `checkpoint`, sinon base du dépôt ombre | Un diff calculé sur une autre racine que la copie de la tentative est refusé. |
| Modèle effectif | Relevé d'usage du journal (`context_report`, sans modèle de session) | Le modèle demandé est affiché à part, jamais pris pour preuve. |
| Durées | `turn.started` et `turn.finished`/`failed`/`interrupted` du journal | Temps écoulé (premier départ → dernière fin) et durée cumulée des tours restent séparés. Les temps écoulés d'essais parallèles ne s'additionnent pas. |
| Test | `CheckRun` joint par `ComparisonProofs::record_check` | Commande, environnement, version (`ranOn`), résultat, durée, provenance (`host` ou `localSimulation`). Joint seulement sur une version déjà lue de la tentative. |
| Contrôle relevé | `goal.checked` du journal de la tâche (`HostCheck`, relevé à part par `refresh`) | Verdict, arbre Git testé, commandes, état, code de sortie, durée. Observation sur sa propre révision, jamais un `CheckRun`. |
| Coût | `AttemptCost` joint par `ComparisonProofs::record_cost` | Montant, devise ISO, origine `measured` ou `estimated`, source. Un coût absent reste « Tarif inconnu », jamais 0. Les devises ne s'additionnent pas. L'hôte n'expose aucun coût par tâche : sans jonction, le tarif reste inconnu. |

## Contrôles relevés par l'hôte (`goal.checked`)

Format observé (Kernel 0.6.1, `core/src/harness/goal/checks.rs`) : sans tour, `{ id, ok, tree, results: [{ command, status, exitCode, durationMs, output }] }`, ou `{ id, ok: false, skipped: true, tree }` sans résultats.

- `tree` est l'**arbre** Git testé. `checkpoint.created`, `.before_turn` et `.restored` portent un **commit** : aucun lien n'est démontré, donc aucune jointure (ni par l'heure, ni par la séquence). Le contrôle reste affiché « sur son propre arbre, non relié au diff » : statut `NotRun` côté `CheckStatus`, jamais comparable, jamais classé, aucune commande de référence tirée de lui. US32 le voit comme non à jour.
- La sortie (`output`) n'est jamais lue ni gardée. La commande est expurgée (`compose::excerpts::mask`), sans caractères de contrôle et bornée à 160 caractères. Seize résultats au plus ; au-delà, ou si la charge est coupée par le journal (`{ truncated }`), le contrôle est marqué partiel mais reste visible (verdict et arbre lus dans le texte coupé, sinon « Résultat coupé dans le journal »). Un arbre qui n'est pas un hash hexadécimal est ignoré.
- Ancienneté : un `checkpoint.created` ou `checkpoint.restored` de la même tâche, de séquence plus grande, est signalé « Checkpoint enregistré après ce contrôle ». Il ne prouve pas que les fichiers ont changé : ce n'est pas « Résultat ancien ».
- Relu à chaque « Relire » (500 événements au plus par tâche, appel séparé du journal des tours). Six contrôles gardés par tentative ; un journal plus court (limite, relance) n'efface rien ; une charge coupée ne remplace pas une charge entière. Un relevé refusé est signalé et les contrôles déjà relevés restent.

## États d'un test

- **Non relevé** : aucun résultat ni contrôle de l'hôte lu pour la tentative courante. Rien ne dit s'il a été exécuté.
- **Non exécuté** : l'hôte a ignoré le contrôle (`skipped`), ou la fixture le simule.
- **Contrôle sur son propre arbre** : un `goal.checked` relevé, non relié au diff (voir plus haut).
- **Sur la version actuelle** : `ranOn` égale la version relue maintenant.
- **Ancien** : la copie a une autre version (relue maintenant ou déjà enregistrée).
- **Version actuelle non relue** : après une relance d'Inser, avant « Relire ». La preuve reste consultable.

Une colonne n'est **comparable directement** que si sa base est prouvée, son test est à jour et sa commande est celle de la majorité stricte des tests, avec au moins une autre colonne dans le même cas.

## Tri

`rank` classe seulement des valeurs comparables : coûts connus d'une même devise, temps écoulés mesurés, tests à jour avec la commande de référence. Les autres colonnes viennent ensuite, avec leur raison (« 1 essai non classé : Tarif inconnu. »). Avec des devises différentes, aucun classement par coût. Aucun champ ne désigne de gagnant.

## Persistance et reprise

- Clé : `inser.agents.comparisonEvidence.<profil>.<groupe>`, distincte de l'enveloppe d'US30 (reçu indépendant).
- Version `1`. Un fichier plus récent reste en lecture seule ; un fichier illisible ou incohérent (autre groupe, autre profil, tâche différente de celle de la tentative) n'est jamais remplacé.
- Chaque écriture relit le fichier sous verrou et n'écrit que si quelque chose a changé : un double clic ou une relecture identique est sans effet.
- `ComparisonProofs::refresh` relit, en lecture seule, `harness_changes` (via `AgentsStore::load_changes`) et `harness_journal` pour chaque tâche démarrée et connectée. Une lecture partielle garde ce qui a été lu et l'indique.
- Les preuves des tentatives précédentes d'une variante (échec puis nouvel essai) restent affichées.

## Contrat pour US32

`Board::reviewed(attempt_id) -> Option<ReviewedAttempt>` rend le groupe, la tentative, la tâche, la base prouvée, la version du diff relue et l'état du test. US32 doit le relire juste avant toute application et refuser si la version a changé, si la base n'est pas prouvée ou si le test n'est pas sur la version actuelle, selon sa propre règle.

## Vue

- « Comparer les preuves » dans le comparateur (`quick_start/comparison.rs`), pour le groupe courant ou rouvert depuis « Comparaisons précédentes ».
- Le tableau se pose par-dessus les volets (`session_panes/evidence.rs`) : base, commande commune, tri, une colonne par variante (modèle, base, diff, test, durées, coût, indications, tentatives précédentes), totaux.
- « Ouvrir le diff » montre la session dans le volet sur l'onglet Changements ; « Ouvrir l'essai » montre la session ; le résultat du test se déplie sur place ; « Relire » ne fait que lire l'hôte.

## Fixture du coordinateur

Même fixture qu'US30 : application compilée avec `--features automation`, harness simulé, `INSER_COMPARISON_DOUBLE=fixture`.

1. Nouvelle session sur `C:/Projets/inser`, saisir une consigne, « Comparer des moteurs », choisir trois couples, « Préparer le départ », « Lancer 3 essais ».
2. « Comparer les preuves ». Sur cette fixture seulement, après la relecture, des preuves **simulées localement** complètent les versions lues, jamais une preuve existante (ni un contrôle déjà relevé par l'hôte) :
   - A : `cargo test -p demo` réussi, coût mesuré 0,42 $ ;
   - B : même commande échouée, tarif absent ;
   - C : contrôle ignoré simulé (« Test non exécuté · simulation locale »), coût estimé 0,30 $ ;
   - D (quatrième essai éventuel) : `bun test` réussi, tarif absent.
3. Vérifier : base commune, trois indications distinctes (« Tarif inconnu », « Test non exécuté », puis « Résultat ancien »), tri par coût, ouverture du résultat, du diff et de l'essai, langues EN et FR.
4. Pour l'ancienneté : faire avancer la copie de A (par exemple un nouveau tour dans son volet, si le tour simulé produit un nouveau checkpoint), puis « Relire ». Le test GPUI obtient ce cas en remplaçant la réponse `harness_changes` de A.
5. Relancer l'application et rouvrir le groupe : les preuves restent, le test de B affiche « version actuelle non relue » jusqu'à « Relire ».
6. Contrôles relevés : le harness simulé n'émet pas `goal.checked`. Le rendu est couvert par le test GPUI `us31_vue_controles_releves_par_l_hote_sur_leur_arbre_sans_sortie` (journal enrichi d'événements au format du Kernel) ; la capture correspondante reste à faire par le coordinateur, sans fixture automatique supplémentaire.
