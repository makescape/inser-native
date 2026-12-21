# Tâches · Retrouver son travail et connecter ses outils

[Plan](plan.md) · [Contrats](contracts/activite.md) · [Recette](quickstart.md) · [Ordre des lots](../plan.md)

Une case cochée atteste la tâche du client dans les limites du [relevé de preuves](#preuves). Les critères de recette et la clôture du ticket restent distincts. Les chemins Rust sont des points d’intégration depuis la racine du dépôt. Les futurs scénarios et les livrables hors du client sont identifiés comme tels. Un chemin de contrat est relatif à ce lot.

## Phase 1 · Préparer la recette

- [x] T170 [P] Préparer des conversations fictives Codex et Claude, des tickets qualifiés et deux connecteurs de même nom dans `crates/inser-agents/src/harness/mock/fixtures.rs`.

## Phase 2 · Établir le socle

- [ ] T171 Définir les versions de provenance et de reprise, conserver les préférences et sessions antérieures dans `crates/inser-agents/src/persist.rs`.
- [ ] T172 Aligner compte, tâche et hôte avant de publier un statut, une notification ou un résultat importé dans `crates/inser-agents/src/store/connect.rs`.

La préparation des données peut avancer en parallèle avec T171. Vérifier le refus d’une capacité absente avant les parcours qui la requièrent. Commencer chaque US par son test en échec, terminer par les trois critères et le résultat mesurable indiqués.

<a id="us34"></a>

## Phase 3 · [US34 · Importer un historique Codex ou Claude](spec.md#us34) · P1

Livrable après le socle. [FR-034 et AC-34.1 à .3](spec.md#us34) · [Contrat](contracts/activite.md#us34)

- [x] T173 [US34] Tester les deux formats sur exemples synthétiques, un dossier déplacé, une entrée corrompue et deux imports interrompus dans `crates/inser-agents/src/store/tests/sessions.rs`.
- [x] T174 [US34] Décrire un import versionné par fournisseur et profil avec lecture bornée via le backend, reprise et déduplication sans toucher aux originaux dans `crates/inser-agents/src/persist.rs`.
- [x] T175 [US34] Exposer deux lecteurs locaux bornés avec validation du format, compte identifié et sélection explicite de la source dans `crates/inser-core/src/backend/mod.rs`.
- [x] T176 [US34] Ajouter la sélection et le bilan par source, expliciter la lecture seule et l’ouverture d’une session distincte dans `crates/inser-agents-shell/src/quick_start.rs`.

**Sortie** — [Recette SC-034](quickstart.md#us34). Pour trois conversations valides et une entrée corrompue, deux imports donnent trois fils uniques et une erreur traçable, zéro tour démarré et des sources inchangées.

<a id="us35"></a>

## Phase 4 · [US35 · Préparer et déléguer une tâche avant le premier tour](spec.md#us35) · P1

Livrable après le socle. [FR-035 et AC-35.1 à .3](spec.md#us35) · [Contrat](contracts/activite.md#us35)

- [x] T177 [US35] Tester une tâche locale et deux tickets, la révision distante modifiée et la reprise après admission dans `crates/inser-agents/src/store/tests/ui_flows.rs`.
- [x] T178 [US35] Séparer identité de tâche et session, relire la version du ticket et rapprocher l’intention de délégation de son admission dans `crates/inser-agents/src/store/sessions.rs`.
- [x] T179 [US35] Implémenter les lectures GitHub et Linear avec pagination, provenance, accès refusé et cache strictement lié au compte dans `crates/inser-core/src/backend/mod.rs`.
- [x] T180 [US35] Proposer le backlog, l’échéance, le rattachement et la prévisualisation de la demande à partir de chaque source dans `crates/inser-agents-shell/src/board.rs`.

**Sortie** — [Recette SC-035](quickstart.md#us35). Trois sources alimentent une liste sans lancer de tour. Deux validations identiques d’une seule délégation produisent au plus une session et aucune écriture chez le fournisseur du ticket.

<a id="us36"></a>

## Phase 5 · [US36 · Traiter les décisions, rappels et notifications](spec.md#us36) · P1

Dépend de [US35](spec.md#us35). [FR-036 et AC-36.1 à .3](spec.md#us36) · [Contrat](contracts/activite.md#us36)

- [x] T181 [US36] Tester des événements répétés, le réveil, le changement de fuseau et la résolution depuis une autre fenêtre dans `crates/inser-agents/src/store/tests/view.rs`.
- [x] T182 [US36] Unifier les identités d’attention, conserver les reports, distinguer lu et traité et projeter badge et notifications depuis les mêmes événements dans `crates/inser-agents/src/derive.rs`.
- [x] T183 [US36] Relier l’activation d’une notification à la demande actuelle, partager le compteur et préserver la recherche d’archives dans `crates/inser-agents-shell/src/palette.rs`.
- [x] T184 [US36] Ajouter le filtre, les réglages de notification et le lien profond vers la demande courante dans le Board et la palette dans `crates/inser-agents-shell/src/board.rs`.

**Sortie** — [Recette SC-036](quickstart.md#us36). Trois événements dupliqués sur deux fenêtres donnent trois entrées uniques. Un report produit au plus un rappel, et une décision résolue disparaît de toutes les vues actives.

<a id="us37"></a>

## Phase 6 · [US37 · Choisir un connecteur MCP et voir son état réel](spec.md#us37) · P1

Livrable après le socle. [FR-037 et AC-37.1 à .3](spec.md#us37) · [Contrat](contracts/activite.md#us37)

- [x] T185 [US37] Vérifier la déduplication du catalogue, les cinq états, l’indisponibilité du protocole et deux projets distincts dans `crates/inser-agents/src/settings/store_tests.rs`.
- [x] T186 [US37] Distinguer définition, portée effective et statut par tâche, comparer les changements et maintenir l’ajout manuel dans `crates/inser-agents/src/settings/mcp.rs`.
- [x] T187 [US37] Ajouter les opérations de statut et de connexion par tâche, traiter les serveurs non découverts et les capacités manquantes dans `crates/inser-agents/src/harness/client.rs`.
- [x] T188 [US37] Présenter le catalogue et les outils découverts, la provenance, l’activation ciblée et le diagnostic par session dans `crates/inser-agents-settings/src/pages/mcp.rs`.

**Sortie** — [Recette SC-037](quickstart.md#us37). Dans deux sessions utilisant le même catalogue, l’activation locale n’en modifie qu’une. Les états connecté, en attente, désactivé, en erreur et à autoriser sont distinguables.

<a id="us38"></a>

## Phase 7 · [US38 · Autoriser un connecteur et utiliser ses prompts](spec.md#us38) · P1

Dépend de [US37](spec.md#us37). [FR-038 et AC-38.1 à .3](spec.md#us38) · [Contrat](contracts/activite.md#us38)

- [x] T189 [US38] Tester connexion annulée, tentative expirée, argument obligatoire manquant et retour tardif après révocation dans `crates/inser-agents/src/settings/store_tests.rs`.
- [x] T190 [US38] Typer les opérations de connexion, leurs états et les prompts, relier les réponses au bon serveur et effacer la tentative terminée dans `crates/inser-agents/src/harness/client.rs`.
- [x] T191 [US38] Prévisualiser le texte du prompt sans le confondre avec une commande, préserver le brouillon lors d’une annulation dans `crates/inser-agents-ui/src/thread/composer.rs`.
- [x] T192 [US38] Ajouter connexion et déconnexion, formulaire d’arguments, aperçu du rendu et insertion volontaire dans le fil choisi dans `crates/inser-agents-settings/src/pages/mcp.rs`.

**Sortie** — [Recette SC-038](quickstart.md#us38). Une autorisation aboutie permet une insertion sans envoi. Annulation, expiration et révocation ne rendent aucun prompt utilisable avec la tentative passée.

## Phase 8 · Vérification croisée

- [ ] T193 [P] Créer le scénario `e2e/3-difficile/D36-import-et-taches.yaml` couvrant un historique relocalisé, une tâche créée puis reportée et une notification ouvrant une demande déjà traitée.
- [ ] T194 Vérifier un ancien profil, une autorisation annulée et deux projets aux droits distincts dans `crates/inser-agents/src/settings/store_tests.rs`.
- [ ] T195 Exécuter les vérifications de [quickstart.md](quickstart.md), consigner capacités, résultats observés, captures expurgées et limites par US. Vérifier la [définition de fini](../checklists/requirements.md) avant de cocher.

## Ordre et parallélisme

Les numéros de phase facilitent le suivi. L’ordre impératif suit les dépendances de chaque US. Les phases indépendantes peuvent avancer après le socle quand elles ne modifient pas les mêmes fichiers. T193 peut être préparée en parallèle de T194. Les actions à effet externe se vérifient sur doubles ou dans un environnement de recette autorisé.

<a id="preuves"></a>

## Preuves du 18 décembre 2026

Les familles de tests indiquées ont sélectionné des tests réussis lors des trois passages de `INSER_HARNESS=mock cargo test --workspace --locked --no-fail-fast` sur l’arbre de `01bebbe`. Les preuves sur double ne valent pas une recette avec fournisseur ou forge réels. Les contrôles sur Kernel 0.6.1 en français et 0.6.8 en anglais utilisent des moteurs d’agent locaux de test.

| Tâches | Repères dans les tests | Portée |
| --- | --- | --- |
| T170, T173 à T176 | `sessions::imports`, `backend::imports`, `quick_start::imports::host_tests`, `un_meme_numero_chez_deux_fournisseurs`, `cinq_etats_et_activation_locale_a_une_seule_session` | Deux formats d’import sur conversations synthétiques. Le compte est facultatif et choisi par l’utilisateur. |
| T177 à T180 | `ui_flows`, `backend::tickets`, `backlog::` | Tâches et lectures de tickets. Les parcours Linear sont uniquement sur double. |
| T181 à T184 | `attention::`, `attention_us36` | Identité, report et affichage des demandes sur double pour les notifications. |
| T185 à T188 | `mcp_presence`, `harness::client::mcp`, `pages::mcp::sessions`, `pages::mcp::tests::ligne_du_test` | Statuts et découverte des outils par la sonde hors session. La connexion dans une session laisse ses outils inconnus. |
| T189 à T192 | `mcp_auth`, `pages::mcp::authorize`, `texte_de_prompt_insere_annulable` | Connexion annulée et traitement des arguments de prompt sur double. |
