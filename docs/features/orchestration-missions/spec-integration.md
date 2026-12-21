# Spec - Intégration des rendus

- **Slug :** orchestration-missions (intégration)
- **Date :** 2026-12-08
- **Statut :** Brouillon. Critères repris tels quels de la version d'ensemble relue par Codex le 2026-12-08 ; à reprendre une fois le [socle](spec-socle.md) approuvé.
- **Dépend de :** le [socle](spec-socle.md) et la [vérification](spec-verification.md)
- **Numérotation :** celle de la version d'ensemble, citée par la [relecture](../../reviews/2026-12-08-codex-spec-orchestration-missions.md). Les renvois vers des critères AC-1, AC-2, AC-6, AC-7 et AC-8 visent cette ancienne version, que le socle remplace.
- **Revérification :** le 2026-12-10, contre orcharness 0.4.0 (`6d32bf80`), nouveau nom du harness alors nommé termorcharness : ce brouillon ne cite aucun chemin du harness ; l'assemblage retiré le 2026-12-01 l'est toujours (`harness_plan_assembly` figure parmi les méthodes retirées, `rpc/src/methods.rs:357`). La relecture de Codex porte sur la version antérieure, sous l'ancien nom.

## Objet

Remplacer l'assemblage manuel du coordinateur par un **candidat** : un worktree où le harness pose les rendus acceptés, dans l'ordre du plan, et qu'il teste avant de le proposer à l'application.

## Critères d'acceptation

- **AC-4.1** - Le harness épingle la base de la mission, la base réelle de chaque tentative et son checkpoint. Il intègre le delta qui va de la base de la tentative à son checkpoint, dans un ordre topologique stable, départagé par l'ordre déclaré.
- **AC-4.2** - La pose est préparée à l'écart, avec les mêmes règles de fusion à blanc et pour de bon. Seul l'arbre exact qui a passé les checks de mission est promu, et seulement si son parent et la révision du plan sont toujours courants ; sinon la pose est refaite. Le journal garde le parent, le résultat, les nœuds membres, les preuves et la décision.
- **AC-4.3** - Sur un conflit ou un check rouge, le dernier candidat vert est conservé. Le journal identifie le delta déclencheur et les nœuds concernés ; un candidat rouge fait de nœuds verts est traité comme une interaction, pas comme la faute du dernier arrivé.
- **AC-4.4** - Un nœud dépendant démarre sur le candidat qui contient ses prédécesseurs intégrés. Sa base réelle est journalisée.
- **AC-4.5** - Remplacer un prédécesseur arrête d'abord les travailleurs des nœuds bâtis dessus, puis les remet en attente. Leurs preuves sont invalidées et leurs worktrees conservés.
- **AC-4.6** - Seul un candidat complet, vérifié et passé par le contrôle final est applicable au projet. La confirmation désigne son commit, la base cible et ses preuves. Elle est périmée, et refusée par l'hôte, si le `HEAD` de la cible, un chemin touché, la révision du plan ou une preuve a changé. Une réponse perdue est réconciliée par le reçu d'application.
- **AC-4.7** - Si la réconciliation conclut à un état incertain du projet, la mission affiche « application incertaine » et refuse toute nouvelle application jusqu'à une décision de l'utilisateur.
- **AC-4.8** - Le candidat avance sans confirmation ; le projet n'est jamais modifié sans elle. Aucun push, aucune fusion, aucune PR.
- **AC-4.9** - Les anciens candidats restent en lecture seule ; les worktrees des tentatives remplacées et les worktrees orphelins sont conservés. Une interruption pendant la pose ou la promotion ne laisse pas de candidat à moitié posé : il est reconstruit depuis le journal.

## Points connus à reprendre

- Revient sur une suppression du 2026-12-01 (assemblage) : l'accord du propriétaire est requis.
- Remplacer un prédécesseur doit couvrir les descendants encore actifs avant leur retour en attente (AC-4.5).
- Les états de la mission du socle sont à étendre : contrôle final refusé, absent ou expiré.
- Le verrou des sessions de travailleurs est déjà dans le socle (son AC-3.7).
