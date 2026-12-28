# Tâches · Du code au brouillon de revue

[Plan](plan.md) · [Contrats](contracts/references.md) · [Recette](quickstart.md) · [Ordre des lots](../plan.md)

Une case cochée atteste la tâche du client dans les limites du [relevé de preuves](#preuves). Les critères de recette et la clôture du ticket restent distincts. Les chemins Rust sont des points d’intégration depuis la racine du dépôt. Les futurs scénarios et les livrables hors du client sont identifiés comme tels. Un chemin de contrat est relatif à ce lot.

## Phase 1 · Préparer la recette

- [ ] T033 [P] Fournir deux chemins homonymes, un renommage, un diff incomplet et une ligne déplacée dans `crates/inser-agents/src/harness/mock/files.rs`.

## Phase 2 · Établir le socle

- [ ] T034 Distinguer contenu figé, origine navigable et version de la pièce avec lecture des anciens brouillons dans `crates/inser-agents/src/compose/attachments.rs`.
- [ ] T035 Rendre l’ajout et le retrait atomiques au niveau du brouillon et qualifier la destination par profil et tâche dans `crates/inser-agents/src/compose/storage.rs`.

La préparation des données peut avancer en parallèle avec T034. Vérifier le refus d’une capacité absente avant les parcours qui la requièrent. Commencer chaque US par son test en échec, terminer par les trois critères et le résultat mesurable indiqués.

<a id="us07"></a>

## Phase 3 · [US07 · Joindre du code et une sortie de terminal](spec.md#us07) · P0

Livrable après le socle. [FR-007 et AC-07.1 à .3](spec.md#us07) · [Contrat](contracts/references.md#us07)

- [x] T036 [US07] Tester la persistance de deux extraits, l’édition non sauvée, les limites et le changement de cible dans `crates/inser-agents/src/compose/drafts.rs`.
- [x] T037 [US07] Définir une action additive de sélection avec provenance et cible, la produire depuis Editor et le terminal et la consommer dans le brouillon Agents dans `crates/inser-ui/src/actions.rs`.
- [x] T038 [US07] Capturer la sélection du tampon courant et brancher le même contrat sur la sélection du terminal dans `crates/inser-terminal/src/view.rs` dans `crates/inser-editor/src/views/code_editor.rs`.
- [x] T039 [US07] Afficher aperçu, taille, retrait et action de mise à jour sans modifier le contenu déjà choisi dans `crates/inser-agents-ui/src/thread/attachments.rs`.

**Sortie** — [Recette SC-007](quickstart.md#us07). Deux extraits prévisualisés puis rouverts sont identiques au texte transmis. Zéro ligne hors sélection et zéro pièce dans le fil B.

<a id="us08"></a>

## Phase 4 · [US08 · Citer une réponse, un fil ou une PR](spec.md#us08) · P0

Livrable après le socle. [FR-008 et AC-08.1 à .3](spec.md#us08) · [Contrat](contracts/references.md#us08)

- [x] T040 [US08] Tester les titres identiques, la citation partielle, la PR inaccessible et le raccourci de recherche des archives dans `crates/inser-agents/src/compose/mentions.rs`.
- [x] T041 [US08] Persister une référence typée et sa sélection, vérifier le périmètre et sérialiser uniquement les éléments revus dans `crates/inser-agents/src/compose/storage.rs`.
- [x] T042 [US08] Offrir la citation d’un passage et la réouverture de la source, qualifier les PR sans importer leur historique dans `crates/inser-agents-ui/src/thread/rows_view.rs`.
- [ ] T043 [US08] Ajouter la sélection par projet, les actions Citer et Prévisualiser et le traitement d’une pièce périmée dans `crates/inser-agents-ui/src/thread/mentions.rs`.

**Sortie** — [Recette SC-008](quickstart.md#us08). Trois pièces de types différents se rouvrent sur leurs sources exactes. Un retrait avant envoi exclut intégralement le contenu concerné.

<a id="us09"></a>

## Phase 5 · [US09 · Choisir la base et la présentation du diff](spec.md#us09) · P0

Livrable après le socle. [FR-009 et AC-09.1 à .3](spec.md#us09) · [Contrat](contracts/references.md#us09)

- [x] T044 [US09] Tester un renommage, une suppression, un binaire, un diff incomplet et les deux numérotations dans `crates/inser-agents/src/review/code_lines.rs`.
- [x] T045 [US09] Résoudre les bornes immuables par racine, comparer hors du fil graphique et ignorer une réponse portant une ancienne sélection dans `crates/inser-core/src/git/mod.rs`.
- [x] T046 [US09] Relier les points de tour aux identités Git du bon dossier et écarter chaque résultat d’une ancienne génération dans `crates/inser-agents/src/review/files.rs`.
- [x] T047 [US09] Ajouter le choix de portée, les deux présentations, les indicateurs de troncature et la conservation de la position dans `crates/inser-agents-ui/src/review/code_lines.rs`.

**Sortie** — [Recette SC-009](quickstart.md#us09). Sur quatre couples de révisions et un état local connus, les deux présentations retrouvent les mêmes lignes modifiées. Aucune réponse obsolète n’est affichée.

<a id="us10"></a>

## Phase 6 · [US10 · Envoyer un lot de remarques multi-lignes](spec.md#us10) · P0

Dépend de [US07](spec.md#us07). [FR-010 et AC-10.1 à .3](spec.md#us10) · [Contrat](contracts/references.md#us10)

- [x] T048 [US10] Vérifier les bornes inclusives, les deux côtés, les trous du diff et la sélection inversée dans `crates/inser-agents-ui/src/review/diff_list/note.rs`.
- [x] T049 [US10] Conserver des notes ordonnées indépendantes, migrer les anciens brouillons et exiger une revalidation en cas de déplacement dans `crates/inser-agents/src/compose/drafts.rs`.
- [x] T050 [US10] Versionner les fiches de note et vérifier la reprise d’une note en texte libre et d’un lot partiellement modifié dans `crates/inser-agents/src/compose/storage.rs`.
- [x] T051 [US10] Relier la sélection au brouillon, afficher les cartes modifiables et séparer l’envoi privé d’une publication dans `crates/inser-agents-ui/src/review/diff_list/note.rs`.

**Sortie** — [Recette SC-010](quickstart.md#us10). Une recette sur deux fichiers et une relance produit exactement une note conservée et un extrait, dans un seul envoi à l’agent, sans publication GitHub.

## Phase 7 · Vérification croisée

- [x] T052 [P] Créer le scénario `e2e/3-difficile/D32-revue-multi-fichiers.yaml` couvrant deux fichiers, deux côtés, un extrait du terminal, retrait, fermeture, reprise et un envoi unique.
- [ ] T053 Vérifier les brouillons historiques, un stockage plein et la non-régression des pièces jointes existantes dans `crates/inser-agents/src/compose/drafts.rs`.
- [ ] T054 Exécuter les vérifications de [quickstart.md](quickstart.md), consigner capacités, résultats observés, captures expurgées et limites par US. Vérifier la [définition de fini](../checklists/requirements.md) avant de cocher.

## Ordre et parallélisme

Les numéros de phase facilitent le suivi. L’ordre impératif suit les dépendances de chaque US. Les phases indépendantes peuvent avancer après le socle quand elles ne modifient pas les mêmes fichiers. T052 peut être préparée en parallèle de T053. Les actions à effet externe se vérifient sur doubles ou dans un environnement de recette autorisé.

<a id="preuves"></a>

## Preuves du 18 décembre 2026

Les familles de tests indiquées ont sélectionné des tests réussis lors des trois passages de `INSER_HARNESS=mock cargo test --workspace --locked --no-fail-fast` sur l’arbre de `01bebbe`. Les preuves sur double ne valent pas une recette avec fournisseur ou forge réels. Les contrôles sur Kernel 0.6.1 en français et 0.6.8 en anglais utilisent des moteurs d’agent locaux de test.

| Tâches | Repères dans les tests | Portée |
| --- | --- | --- |
| T036 à T039 | `compose::drafts::excerpt_tests`, `thread::excerpt_inbox`, `views::code_editor::selection`, `view::selection::tests::provenance_du_terminal` | Sélection et cartes d’extrait. La preuve du parcours complet sur hôte reste distincte. |
| T040 à T042 | `compose::mentions`, `compose::drafts::reference_tests`, `thread::references::tests` | Citations, homonymes et archivage. La sélection par projet dans la liste reste à contrôler. |
| T044 à T047 | `review::code_lines`, `review::files::compare`, `git::compare` | Comparaison et portée des lignes. |
| T048 à T051 | `review::diff_list::note`, `compose::drafts::note_tests` | Notes versionnées et modification partielle d’un lot sur double. |
