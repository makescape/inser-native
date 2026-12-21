# Spec - Enveloppe de mission

- **Slug :** orchestration-missions (enveloppe)
- **Date :** 2026-12-08
- **Statut :** Brouillon. Critères repris tels quels de la version d'ensemble relue par Codex le 2026-12-08 ; à reprendre une fois le [socle](spec-socle.md) approuvé.
- **Dépend de :** le [socle](spec-socle.md)
- **Numérotation :** celle de la version d'ensemble, citée par la [relecture](../../reviews/2026-12-08-codex-spec-orchestration-missions.md). Les renvois vers des critères AC-1, AC-2, AC-6, AC-7 et AC-8 visent cette ancienne version, que le socle remplace.
- **Revérification :** le 2026-12-10, contre orcharness 0.4.0 (`6d32bf80`), nouveau nom du harness alors nommé termorcharness : ce brouillon ne cite aucun chemin du harness ; chaque travailleur reçoit toujours une copie du budget du coordinateur (`kernel/core/src/harness/workers/spawn.rs:222-223`), et le budget partagé retiré le 2026-12-01 l'est toujours (`harness_budget_pool`, `rpc/src/methods.rs:354`). La relecture de Codex porte sur la version antérieure, sous l'ancien nom.

## Objet

Donner à une mission un **plafond** en tokens, en dollars et en durée, tenu par des réservations à l'admission. Sans cette spec, chaque travailleur a une copie du budget du coordinateur.

## Critères d'acceptation

- **AC-5.1** - Une mission a une enveloppe en tokens, en dollars et en durée. Elle part de zéro à l'approbation du plan et couvre le coordinateur, les tours de décision, les délégations, les relectures et les remplacements.
- **AC-5.2** - À chaque admission et pour chaque dimension : dépensé + réservations ouvertes + nouvelle réservation ≤ plafond. Une réservation est débitée et libérée une seule fois, depuis un reçu identifié. Une consommation inconnue garde sa réserve jusqu'à réconciliation.
- **AC-5.3** - Le mode strict garantit le plafond. Il n'est offert que si chaque modèle a un prix, si le moteur mesure son usage et s'il accepte une borne posée avant chaque appel. Sinon l'enveloppe est « estimée » : c'est affiché, la borne de dépassement est dite quand elle est connue, « inconnue » sinon, et un plafond en tokens est obligatoire.
- **AC-5.4** - À 80 % de l'enveloppe, réservations comprises, l'utilisateur est notifié.
- **AC-5.5** - Enveloppe épuisée : plus aucune admission. Les travailleurs en cours sont arrêtés à la fin de leur appel d'outil, ou après 60 s si rien ne rend la main. La mission passe en pause. Relever l'enveloppe est une révision du plan à approuver, suivie d'une reprise explicite ; ce qui est accepté ou intégré est gardé.
- **AC-5.6** - La durée court tant qu'un appel de modèle ou une commande de la mission est actif ; elle n'est suspendue que lorsque rien ne tourne, et elle est conservée au redémarrage. Un nœud a aussi sa durée maximale (45 minutes par défaut).
- **AC-5.7** - Quatre limites sont distinctes : taille du plan, tentatives cumulées et place prise par les worktrees, travailleurs simultanés, places par moteur. Un remplacement n'est pas refusé parce que les nœuds du plan ont déjà consommé le total de travailleurs.
- **AC-5.8** - Un nœud tient sa place de travailleur de l'admission à l'acceptation ou à la clôture de la tentative, questions, cartes d'autorisation et corrections comprises. La relecture prend une place de moteur à part, prêtée par le nœud relu quand c'est le même moteur.
- **AC-5.9** - Les nœuds prêts attendent dans une file stable, dans l'ordre du plan, sans refus rendu au modèle. Une attente que seul l'utilisateur peut lever (réservation plus grande que l'enveloppe) est signalée.
- **AC-5.10** - Seul l'utilisateur relève une limite ; un modèle ne le peut pas.
- **AC-5.11** - Annuler un nœud annule ses descendants et laisse les autres branches continuer. Annuler la mission est terminal : ses travailleurs reçoivent le signal d'arrêt, le dernier candidat vert est gardé en lecture seule et n'est pas applicable, les worktrees restent consultables (AC-7.7).

## Points connus à reprendre

- Revient sur une suppression du 2026-12-01 (budget partagé) : l'accord du propriétaire est requis.
- Le mode strict doit borner tous les tokens facturables avant chaque appel ; le mode estimé doit qualifier le dépassement d'ensemble (AC-5.2, AC-5.3).
- Le banc a besoin d'une règle propre au coût et au respect du plafond : H3 juge la réussite, pas un plafond.
- Les places, la file et l'annulation (AC-5.7 à AC-5.11) sont désormais dans le socle ; ne garder ici que ce qui touche à l'enveloppe.
