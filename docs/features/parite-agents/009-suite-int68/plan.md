# Plan · Passer au vert sur Mac et solder la dette

[Spécification](spec.md) · [Étude](research.md) · [Contrats amont proposés](contracts/amont-orcharness.md) · [Tâches](tasks.md) · [Recette](quickstart.md)

## Découpage proposé

Trois vagues indépendantes. Elles peuvent avancer en parallèle, car chacune attend une chose différente.

```
Vague 1 · inser seul (a)          Vague 2 · ressources (c)          Vague 3 · amont (b)
--------------------------        ------------------------          ---------------------------
US50 tests stables  ---+          US49 signature ---> US64 maj      Rédiger AMONT-1 à 9
US51 relais confirmé   |          US55 tickets + avis               (côté orcharness, hors lot)
US52 clavier           |          US56 PR réelle                          |
US53 vrais processus   +--> suite verte, condition de                    v
US57 échéance + doc    |    clôture de toutes les US       Kernel candidat sur Mac
US60 voie automation   |                                   (INSER_HARNESS_PACKAGE)
US65 génération        |          US57 vrai simulateur                    |
US66 squash            |          US59 comptes moteurs                    v
US67 noms historiques -+          US62 second Mac           US54 US58 US59 US60 US61 US63
                                                            US52 (ancien chemin) US62 (si B)
```

**Premier résultat autonome** — [US50](spec.md#us50). Sans suite stable, aucune autre clôture n’est fiable.

**Premier résultat visible** — [US51](spec.md#us51). Il fait passer le parcours 08 au vert sans aucune dépendance.

**Extension du 17 décembre** — Les US68 à US93 reprennent les restes relevés à la relecture des preuves ([spécification](spec.md#extension-17-decembre)). Elles rejoignent les mêmes vagues selon leur catégorie. Vague 1, inser seul : [US69](spec.md#us69), [US70](spec.md#us70), [US78](spec.md#us78), [US81](spec.md#us81), [US83](spec.md#us83). Vague 2, ressource du propriétaire : [US68](spec.md#us68), [US71](spec.md#us71), [US72](spec.md#us72), [US74](spec.md#us74), [US75](spec.md#us75), [US76](spec.md#us76), [US77](spec.md#us77), [US80](spec.md#us80), [US87](spec.md#us87), [US89](spec.md#us89), [US91](spec.md#us91), [US92](spec.md#us92). Vague 3, contrat amont : [US73](spec.md#us73), [US82](spec.md#us82), [US84](spec.md#us84), [US85](spec.md#us85), [US86](spec.md#us86), [US90](spec.md#us90). À trancher avant toute tâche : [US79](spec.md#us79), [US88](spec.md#us88), [US93](spec.md#us93).

## Conception

Les [règles communes](../plan.md) s’appliquent : E/S dans `inser-core`, logique pure dans `inser-agents`, rendu dans les vues et la coquille. Chaque capacité amont reste fermée tant que l’hôte ne l’annonce pas. Un double qui l’annonce sert aux tests, jamais à la clôture.

| US | Catégorie | Appui | Point d’intégration principal | Tâches |
|---|---|---|---|---|
| [US49](spec.md#us49) | c | P | [scripts-release.ts](../../../../scripts-release.ts), [install.sh](../../../../packaging/install.sh) | [T257 à T260](tasks.md#us49) |
| [US50](spec.md#us50) | a | L | [project_actions/tests.rs](../../../../crates/inser-core/src/backend/local_process/project_actions/tests.rs), [journal.rs](../../../../crates/inser-agents/src/review/publication/journal.rs) | [T261 à T264](tasks.md#us50) |
| [US51](spec.md#us51) | a | L | [relay_preview.rs](../../../../crates/inser-agents-ui/src/thread/model_picker/relay_preview.rs), [relay/preview.rs](../../../../crates/inser-agents/src/store/relay/preview.rs) | [T265 à T267](tasks.md#us51) |
| [US52](spec.md#us52) | a + b | L+K+H | [code_lines.rs](../../../../crates/inser-agents/src/review/code_lines.rs), [diff_list/note.rs](../../../../crates/inser-agents-ui/src/review/diff_list/note.rs) | [T268 à T271](tasks.md#us52) |
| [US53](spec.md#us53) | a | L+E | [project_actions.rs](../../../../crates/inser-agents/src/review/terminals/project_actions.rs), [project_actions_panel.rs](../../../../crates/inser-agents-ui/src/review/task_terminal/project_actions_panel.rs) | [T272 à T275](tasks.md#us53) |
| [US54](spec.md#us54) | b | K+H | [review/actions.rs](../../../../crates/inser-agents/src/review/actions.rs), [session_menu.rs](../../../../crates/inser-agents-shell/src/session_menu.rs) | [T276 à T278](tasks.md#us54) |
| [US55](spec.md#us55) | c | E+P | [tickets.rs](../../../../crates/inser-core/src/backend/tickets.rs), [notifications.rs](../../../../crates/inser-app/src/notifications.rs) | [T279 à T282](tasks.md#us55) |
| [US56](spec.md#us56) | c (+ b) | K+E+P | [publication.rs](../../../../crates/inser-agents/src/review/publication.rs), [session_panel/publication.rs](../../../../crates/inser-core/src/session_panel/publication.rs) | [T283 à T286](tasks.md#us56) |
| [US57](spec.md#us57) | c + a | L+E+P | [ledger.rs](../../../../crates/inser-core/src/backend/devices/ledger.rs), [devices.rs](../../../../crates/inser-core/src/backend/devices.rs) | [T287 à T290](tasks.md#us57) |
| [US58](spec.md#us58) | b | K+H | [store/history.rs](../../../../crates/inser-agents/src/store/history.rs), [harness/client.rs](../../../../crates/inser-agents/src/harness/client.rs) | [T291 à T293](tasks.md#us58) |
| [US59](spec.md#us59) | b + c | H+P | [resume.rs](../../../../crates/inser-agents/src/persist/imports/resume.rs), [quick_start/imports.rs](../../../../crates/inser-agents-shell/src/quick_start/imports.rs) | [T294 à T296](tasks.md#us59) |
| [US60](spec.md#us60) | b + a | K+H+L | [new_session/roots.rs](../../../../crates/inser-agents/src/new_session/roots.rs), [quick_start/roots.rs](../../../../crates/inser-agents-shell/src/quick_start/roots.rs) | [T297 à T300](tasks.md#us60) |
| [US61](spec.md#us61) | b | H+S | [schedule.rs](../../../../crates/inser-core/src/harness/schedule.rs) | [T301 à T303](tasks.md#us61) |
| [US62](spec.md#us62) | à trancher + c | S+P | [attachment.rs](../../../../crates/inser-core/src/harness/attachment/mod.rs) | [T304 à T307](tasks.md#us62) |
| [US63](spec.md#us63) | b | K+H | [operator.rs](../../../../crates/inser-agents/src/review/missions/operator.rs), [mission_tab.rs](../../../../crates/inser-agents-ui/src/review/mission_tab.rs) | [T308 à T310](tasks.md#us63) |
| [US64](spec.md#us64) | a + c | L+P | [app_update/mod.rs](../../../../crates/inser-core/src/app_update/mod.rs), [swap.sh](../../../../crates/inser-core/src/app_update/swap.sh) | [T311 à T314](tasks.md#us64) |
| [US65](spec.md#us65) | a | L | [service.rs](../../../../crates/inser-core/src/harness/service.rs), [service/client.rs](../../../../crates/inser-core/src/harness/service/client.rs) | [T315 à T317](tasks.md#us65) |
| [US66](spec.md#us66) | a | L+E | [panel/squash.rs](../../../../crates/inser-agents/src/review/panel/squash.rs), [pr_ci/squash.rs](../../../../crates/inser-core/src/session_panel/pr_ci/squash.rs) | [T318 à T320](tasks.md#us66) |
| [US67](spec.md#us67) | a | L | [Makefile](../../../../Makefile), README des exceptions | [T321 à T323](tasks.md#us67) |
| [US68](spec.md#us68) | a + c | L+E+P | [mod.rs](../../../../crates/inser-core/src/app_update/mod.rs), [scripts-release.ts](../../../../scripts-release.ts) | [T326 à T329](tasks.md#us68) |
| [US69](spec.md#us69) | a | L+K | [run.ts](../../../../e2e/run.ts), [automation.rs](../../../../crates/inser-app/src/automation.rs) | [T330 à T333](tasks.md#us69) |
| [US70](spec.md#us70) | a | L+K | [drift_tests.rs](../../../../crates/inser-agents/src/harness/drift_tests.rs), [package.rs](../../../../crates/inser-core/src/harness/package.rs) | [T334 à T337](tasks.md#us70) |
| [US71](spec.md#us71) | a + c | L+E+P | [package.rs](../../../../crates/inser-core/src/harness/package.rs), [update.rs](../../../../crates/inser-agents/src/harness/update.rs) | [T338 à T341](tasks.md#us71) |
| [US72](spec.md#us72) | a + c | L+P | [steer.rs](../../../../crates/inser-agents/src/store/queue/steer.rs), [compact.rs](../../../../crates/inser-agents/src/store/compact.rs) | [T342 à T345](tasks.md#us72) |
| [US73](spec.md#us73) | b | K+H+L | [variant.rs](../../../../crates/inser-agents/src/review/variant.rs), [client.rs](../../../../crates/inser-agents/src/harness/client.rs) | [T346 à T349](tasks.md#us73) |
| [US74](spec.md#us74) | a + c | L+E+P | [references.rs](../../../../crates/inser-agents/src/compose/references.rs), [references.rs](../../../../crates/inser-agents-ui/src/thread/references.rs) | [T350 à T353](tasks.md#us74) |
| [US75](spec.md#us75) | c + a | L+E+P | [pr_ci.rs](../../../../crates/inser-core/src/session_panel/pr_ci.rs), [pr_discussions.rs](../../../../crates/inser-core/src/session_panel/pr_discussions.rs) | [T354 à T357](tasks.md#us75) |
| [US76](spec.md#us76) | c | E+P | [pr_review.rs](../../../../crates/inser-core/src/session_panel/pr_review.rs), [public.rs](../../../../crates/inser-agents-shell/src/session_panel/pr_discussions/public.rs) | [T358 à T361](tasks.md#us76) |
| [US77](spec.md#us77) | c + a | L+E+P | [pr_stack.rs](../../../../crates/inser-core/src/session_panel/pr_stack.rs), [github.rs](../../../../crates/inser-core/src/session_panel/pr_stack/github.rs) | [T362 à T365](tasks.md#us77) |
| [US78](spec.md#us78) | a | L+E | [servers.rs](../../../../crates/inser-core/src/session_panel/servers.rs), [servers.rs](../../../../crates/inser-agents-shell/src/session_panel/servers.rs) | [T366 à T368](tasks.md#us78) |
| [US79](spec.md#us79) | à trancher + c | E+S+P | [preview.rs](../../../../crates/inser-app/src/preview.rs), [proof.rs](../../../../crates/inser-agents-ui/src/review/preview/proof.rs) | [T369 à T372](tasks.md#us79) |
| [US80](spec.md#us80) | c | E+P | [window_capture.rs](../../../../crates/inser-app/src/window_capture.rs), [native.rs](../../../../crates/inser-core/src/backend/window_capture/native.rs) | [T373 à T375](tasks.md#us80) |
| [US81](spec.md#us81) | a | L | [stop.rs](../../../../crates/inser-agents/src/thread/agents/stop.rs), [departures.rs](../../../../crates/inser-agents/src/review/missions/departures.rs) | [T376 à T379](tasks.md#us81) |
| [US82](spec.md#us82) | b + a | H+L+P | [goals.rs](../../../../crates/inser-agents/src/store/goals.rs), [versions.rs](../../../../crates/inser-agents/src/thread/changes/versions.rs) | [T380 à T383](tasks.md#us82) |
| [US83](spec.md#us83) | a | L | [comparison.rs](../../../../crates/inser-agents/src/store/sessions/comparison.rs), [comparison.rs](../../../../crates/inser-agents-shell/src/quick_start/comparison.rs) | [T384 à T387](tasks.md#us83) |
| [US84](spec.md#us84) | b + a | H+L | [apply_host.rs](../../../../crates/inser-agents/src/review/actions/apply_host.rs), [choice.rs](../../../../crates/inser-agents-ui/src/review/review_actions/choice.rs) | [T388 à T391](tasks.md#us84) |
| [US85](spec.md#us85) | b + a | H+L+P | [assembly.rs](../../../../crates/inser-agents/src/harness/contract/assembly.rs), [assembly.rs](../../../../crates/inser-agents-ui/src/review/mission_tab/assembly.rs) | [T392 à T395](tasks.md#us85) |
| [US86](spec.md#us86) | b + a | K+H+L | [presence.rs](../../../../crates/inser-agents/src/settings/mcp/presence.rs), [sessions.rs](../../../../crates/inser-agents-settings/src/pages/mcp/sessions.rs) | [T396 à T399](tasks.md#us86) |
| [US87](spec.md#us87) | a + c | K+E+P | [auth.rs](../../../../crates/inser-agents/src/settings/mcp/auth.rs), [authorize.rs](../../../../crates/inser-agents-settings/src/pages/mcp/authorize.rs) | [T400 à T403](tasks.md#us87) |
| [US88](spec.md#us88) | à trancher + c | S+E+P | [triggers.rs](../../../../crates/inser-core/src/harness/triggers.rs), [triggers.rs](../../../../crates/inser-agents-settings/src/pages/schedules/triggers.rs) | [T404 à T407](tasks.md#us88) |
| [US89](spec.md#us89) | a + c | L+E+P | [protocol.rs](../../../../crates/inser-core/src/control_mcp/protocol.rs), [control.rs](../../../../crates/inser-agents/src/settings/mcp/control.rs) | [T408 à T411](tasks.md#us89) |
| [US90](spec.md#us90) | b + a | K+H+L | [external.rs](../../../../crates/inser-agents/src/store/approvals/external.rs), [actions.rs](../../../../crates/inser-core/src/control_mcp/actions.rs) | [T412 à T415](tasks.md#us90) |
| [US91](spec.md#us91) | a + c | L+P | [library.rs](../../../../crates/inser-core/src/store/library.rs), [library.rs](../../../../crates/inser-agents-shell/src/session_panel/dashboard/library.rs) | [T416 à T419](tasks.md#us91) |
| [US92](spec.md#us92) | a + c | L+P | [library.rs](../../../../crates/inser-agents/src/review/files/library.rs), [document.rs](../../../../crates/inser-agents-ui/src/review/files_tab/document.rs) | [T420 à T423](tasks.md#us92) |
| [US93](spec.md#us93) | à trancher + c | S+P | [guest.rs](../../../../crates/inser-core/src/harness/guest.rs), [guest.rs](../../../../crates/inser-agents-shell/src/session_panel/dashboard/library/guest.rs) | [T424 à T427](tasks.md#us93) |

- **K** — contrat déjà décrit par le Kernel, à négocier et à tester.
- **H** — garantie à ajouter côté hôte (US amont proposée).
- **L** — logique locale dans inser.
- **E** — intégration à une plateforme ou à un outil tiers.
- **S** — service ou client supplémentaire.
- **P** — ressource ou autorisation du propriétaire.

## Ordre conseillé

1. **US50** d’abord, puis les autres US de la vague 1 dans n’importe quel ordre.
2. **Demander les ressources** de la vague 2 au propriétaire dès le départ : certificat, comptes GitHub et Linear d’essai, Xcode et SDK Android, autorisation des notifications, second Mac. Chaque ressource débloque une US précise.
3. **Rédiger les US amont** de la vague 3 en commençant par AMONT-1 (seul 🔴 bureau) puis AMONT-4 et AMONT-2. Intégrer un Kernel candidat sur profils jetables, comme décrit à l’étape 4 du [plan commun](../plan.md#du-ticket-au-paquet).

## Activation et retour arrière

- Une capacité amont s’active seulement sur annonce de l’hôte. Les paquets 0.6.1 et 0.6.8 gardent leur comportement actuel, prouvé par un test de non-régression par US.
- Aucune option du Kernel (`changes.publish`, `missions`) n’est activée pour les besoins d’un écran. Le propriétaire l’active sur un profil jetable de recette.
- Une preuve réelle se joue sur une copie isolée : profil jetable, dépôts d’essai, comptes d’essai. Aucune donnée personnelle dans les captures.
- Toute publication (release, PR, commentaire) exige une demande explicite au moment de la recette.

## Décision de livraison

Une US est close quand ses trois AC, son SC et sa preuve réelle sont réunis, en français et en anglais si elle a une interface. Une US dont la dépendance externe manque reste ouverte avec sa limite nommée. Elle ne passe pas au vert sur double. Le lot est clos quand le comparatif est rejoué sur le commit final et que chaque parcours visé a son nouvel état justifié.
