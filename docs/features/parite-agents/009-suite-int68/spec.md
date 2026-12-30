# Passer au vert sur Mac et solder la dette

Lot 09 · Spécification proposée le 17 décembre 2026 · [Périmètre et priorités](../spec.md)

Transformer les parcours encore partiels de la candidate int68 en parcours prouvés sur Mac, avec de vrais paquets, de vrais comptes d’essai et de vrais processus. Solder la dette relevée pendant la campagne.

[Étude](research.md) · [Plan](plan.md) · [Contrats amont proposés](contracts/amont-orcharness.md) · [Tâches](tasks.md) · [Recette](quickstart.md)

## Point de départ

`main` porte le commit `963e543`, squash de la candidate int68 (US01 à US48). Il est poussé sur `origin/main` depuis le 17 décembre. La campagne a relevé ces états, non rejoués pour cette rédaction :

- **Comparatif** — sur les 29 parcours du [comparatif](../../../reviews/2026-12-15-comparatif-agents.md), inser int68 compte 18 🟢, 9 🟡 et 2 🔴. Pour mémoire, T3 Code 27/2/0, Synara 27/2/0, Paradev 20/9/0.
- **Tickets bureau** — 62 tickets : 43 🟢, 18 🟡, 1 🔴 ([DEV-INS-43](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-43)).
- **Périmètre** — Mac Apple Silicon, Kernel et Bash. Windows est en standby et l’application mobile est reportée (décisions du 17 décembre). Ces deux volets sont recensés en [fin de document](#windows-standby), sans US active.

Une US de ce lot ne crée pas de nouvelle fonction produit. Elle lève la limite qui empêche une US déjà livrée de passer au vert, ou elle solde une dette nommée.

## Trois catégories de travail

| Catégorie | Sens | Conséquence |
|---|---|---|
| **a · inser seul** | Le code, la recette et la preuve dépendent seulement du dépôt inser et d’un Mac. | Peut démarrer tout de suite. |
| **b · contrat amont** | La limite vient du contrat RPC 4 servi par orcharness. Inser a déjà la logique, gardée fermée. | Rédiger d’abord l’US amont proposée dans [contracts/amont-orcharness.md](contracts/amont-orcharness.md), puis intégrer un Kernel candidat. Rien n’est écrit côté orcharness par ce lot. |
| **c · ressource du propriétaire** | La preuve exige un certificat, un compte d’essai, un second Mac, un outil installé ou une autorisation. | Bloqué tant que la ressource n’est pas fournie. Le code peut avancer sur double. |

## Parcours du comparatif à passer au vert

| N° | Parcours | État int68 | Limite constatée | US | Catégorie |
|---|---|---|---|---|---|
| 02 | Retrouver son historique | 🟡 | Reprise native indisponible faute de contrat hôte. | [US59](#us59) | b |
| 05 | Préparer le travail | 🟡 | GitHub et Linear simulés, aucun avis système réel. | [US55](#us55) | c |
| 08 | Changer de moteur ou de compte | 🟡 | Confirmation du relais jamais jouée à l’écran. | [US51](#us51) | a |
| 09 | Revenir sur un essai | 🟡 | Annuler et rétablir seulement sur double exclusif. | [US58](#us58) | b |
| 12 | Plusieurs dépôts dans un fil | 🔴 | Départ refusé : l’hôte ne rattache aucun résultat à une racine. Sélecteur natif non pilotable. | [US60](#us60) | b + a |
| 13 | Isoler puis préparer l’environnement | 🟡 | Actions sur hôte de fixture. Copie toujours conservée faute de jeton Kernel. | [US53](#us53) · [US54](#us54) | a · b |
| 15 | Tester une interface native | 🟡 | Aucun vrai simulateur ni émulateur. | [US57](#us57) | c + a |
| 17 | Faire plusieurs remarques | 🟡 | `old_path` absent du contrat. Cartes non atteignables au clavier. | [US52](#us52) | a + b |
| 18 | Créer une PR | 🟡 | Aucun `git push` réel depuis inser. | [US56](#us56) | c (+ b) |
| 24 | Programmer du travail | 🟡 | Planification sur double, sans admission idempotente réelle. | [US61](#us61) | b |
| 28 | Piloter à distance | 🔴 | Aucun transport réel. Mobile reporté. | [US62](#us62) | à trancher + c |

Les 18 autres parcours sont des acquis à protéger : 01, 03, 04, 06, 07, 10, 11, 14, 16, 19, 20, 21, 22, 23, 25, 26, 27 et 29.

**Hypothèse sur le parcours 28.** Les trois concurrents proposent un client mobile. Tant que le mobile est reporté, un transport réel entre deux postes rendra le parcours utilisable sur Mac, sans garantir le 🟢 du comparatif. Le classement reste à décider au moment de la relecture.

## Tickets encore partiels et dette relevée

| Ticket | Limite restante | US |
|---|---|---|
| [DEV-INS-1](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-1) · [DEV-INS-2](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-2) | Signature, notarisation et installation testées sur doubles seulement. | [US49](#us49) |
| [DEV-INS-7](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-7) · [DEV-INS-8](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-8) | Méthodes d’assemblage et de budget retirées. Canal client des missions et contrat parent DEV-TOAUTH-33 absents. | [US63](#us63) |
| [DEV-INS-16](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-16) | AC5 partiel : occurrences historiques de l’ancien nom justifiées mais non inventoriées. | [US67](#us67) |
| [DEV-INS-28](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-28) | Voir parcours 08. | [US51](#us51) |
| [DEV-INS-29](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-29) | Voir parcours 09. | [US58](#us58) |
| [DEV-INS-34](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-34) | Voir parcours 17. | [US52](#us52) |
| [DEV-INS-38](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-38) · [DEV-INS-39](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-39) | Réel joué en public FR et privé EN seulement. Aucun push réel. | [US56](#us56) |
| [DEV-INS-43](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-43) | Voir parcours 12. | [US60](#us60) |
| [DEV-INS-44](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-44) · [DEV-INS-45](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-45) | Voir parcours 13. | [US53](#us53) · [US54](#us54) |
| [DEV-INS-50](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-50) | Voir parcours 15. Marqueur de libération dépendant de l’horloge. | [US57](#us57) |
| [DEV-INS-58](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-58) | Voir parcours 02. | [US59](#us59) |
| [DEV-INS-59](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-59) · [DEV-INS-60](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-60) | Voir parcours 05. | [US55](#us55) |
| [DEV-INS-64](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-64) | Voir parcours 24. | [US61](#us61) |
| [DEV-INS-68](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-68) | Voir parcours 28. | [US62](#us62) |
| Dette · tests | 5 tests d’actions de projet exposés au SIGKILL de macOS sous charge. Test de journal intermittent. Avertissements clippy. | [US50](#us50) |
| Dette · mise à jour | Témoin `.child` laissé par `swap.sh`. Jamais essayé sur un vrai paquet publié. | [US64](#us64) |
| Dette · service | Génération du propriétaire non publiée aux clients. | [US65](#us65) |
| Dette · squash | Tête changée détectée seulement à la confirmation. Titre long tronqué. | [US66](#us66) |

## Parcours et dépendances

| Histoire | Priorité | Catégorie | Dépendance externe |
|---|---|---|---|
| [US49 · Installer une version signée et notarisée](#us49) | P0 | c | Certificat Developer ID, profil de notarisation, second Mac |
| [US50 · Rendre la suite de tests stable sous charge](#us50) | P0 | a | Aucune |
| [US51 · Confirmer un relais jusqu’au nouveau fil](#us51) | P1 | a | Aucune (comptes fournisseurs en option) |
| [US52 · Remarques au clavier et fichier renommé](#us52) | P1 | a + b | AMONT-7 pour l’ancien chemin |
| [US53 · Actions de projet sur de vrais processus](#us53) | P1 | a | Aucune |
| [US54 · Libérer une copie revérifiée par l’hôte](#us54) | P1 | b | AMONT-4, Kernel candidat |
| [US55 · Vrais tickets et vrais avis système](#us55) | P1 | c | Compte GitHub et espace Linear d’essai, autorisation des notifications |
| [US56 · Publier une vraie PR en brouillon](#us56) | P1 | c (+ b) | Compte et dépôts GitHub d’essai, accord pour `changes.publish` |
| [US57 · Vrai simulateur et vrai émulateur](#us57) | P1 | c + a | Xcode, SDK Android, levée de la décision du 16 décembre |
| [US58 · Annuler et rétablir sur le vrai Kernel](#us58) | P1 | b | AMONT-2, Kernel candidat |
| [US59 · Reprendre nativement une conversation importée](#us59) | P1 | b + c | AMONT-3, comptes Codex et Claude d’essai |
| [US60 · Session multi-dépôt attribuée par racine](#us60) | P1 | b + a | AMONT-1, Kernel candidat |
| [US64 · Mise à jour propre sur un vrai paquet](#us64) | P1 | a + c | US49, canal de publication de test |
| [US61 · Programmer sur l’hôte réel](#us61) | P2 | b | AMONT-5, Kernel candidat |
| [US62 · Rattacher un hôte distant réel](#us62) | P2 | à trancher + c | Choix du transport, second Mac |
| [US63 · Missions : canal client et contrat parent](#us63) | P2 | b | AMONT-8 (DEV-TOAUTH-33) |
| [US65 · Génération du propriétaire publiée](#us65) | P2 | a | Aucune |
| [US66 · Squash : tête changée et titre long](#us66) | P2 | a | Compte GitHub d’essai pour la preuve réelle |
| [US67 · Inventorier les noms historiques](#us67) | P2 | a | Aucune |

**Preuve de clôture.** Chaque US nomme sa preuve attendue. « Réel » veut dire vrai paquet orcharness, vrai processus, vrai compte d’essai ou vrai outil système. « Double » veut dire harness simulé, banc synthétique ou transport en mémoire. Une US ne passe au vert que sur la preuve réelle demandée, en français et en anglais quand elle a une interface. Une preuve sur double reste une étape et se note comme telle.

<a id="us49"></a>

## US49 · Installer une version signée et notarisée · P0 · c

En tant qu’utilisateur sur Mac Apple Silicon, je veux installer inser depuis la release publiée sans alerte de Gatekeeper afin de l’adopter sans contourner la sécurité du système.

**Pourquoi ce rang** — Toute la suite se diffuse par ce canal. Le contrôle de l’identifiant `dev.inser.app` ([scripts-release.ts](../../../../scripts-release.ts)) et l’[installation en une commande](../../../../packaging/install.sh) existent, mais seulement testés sur doubles. La [recette Developer ID](../../../recette-developer-id.md) n’a aucune ligne remplie.

**FR-049** — La release doit fournir un bundle signé Developer ID, notarisé, avec ticket agrafé. L’installation en une commande vérifie signature et empreinte avant de remplacer quoi que ce soit. Un échec laisse l’installation précédente intacte.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-49.1 | une build produite sur le Mac de publication avec le certificat du propriétaire | je lance `spctl --assess` et `xcrun stapler validate` sur le bundle | les deux réussissent et l’identifiant signé est `dev.inser.app` |
| AC-49.2 | un second Mac sur une session de test vierge | j’installe par la commande documentée, puis j’ouvre une copie téléchargée par Safari | inser s’ouvre sans alerte de contournement et une seconde installation ne duplique rien |
| AC-49.3 | une archive dont l’empreinte ou la signature ne correspond pas | l’installation s’exécute | elle s’arrête avec un message actionnable et l’inser déjà installé reste inchangé |

**SC-049 · Test mesurable** — Deux versions successives installées sur le second Mac. La grille de la recette Developer ID compte zéro ligne « non validé » et les autorisations macOS sont conservées.

**Dépendances** — Certificat Developer ID et profil de notarisation du propriétaire. Second Mac ou session macOS dédiée. Toute publication exige une demande explicite.

**Preuve de clôture** — Réel uniquement : sorties `codesign`, `spctl` et `stapler`, grille remplie, captures du premier lancement en français et en anglais. Les tests sur doubles existants ne suffisent pas.

[Découpage](tasks.md#us49) · [Recette](quickstart.md#us49)

<a id="us50"></a>

## US50 · Rendre la suite de tests stable sous charge · P0 · a

En tant que mainteneur, je veux que la suite complète donne le même verdict sur une machine chargée afin qu’un échec désigne un défaut d’inser et non l’état du poste.

**Pourquoi ce rang** — Chaque US de ce lot se clôt sur une suite verte. Cinq tests de [project_actions/tests.rs](../../../../crates/inser-core/src/backend/local_process/project_actions/tests.rs) peuvent recevoir un SIGKILL de macOS sous forte charge. `review::publication::journal` a échoué une fois sur deux passes pendant la campagne. Clippy relevait 91 avertissements sur int68.

**FR-050** — Un test qui lance un vrai processus doit distinguer un enfant tué par le système avant toute sortie d’un défaut d’inser, avec un nombre borné de tentatives et un diagnostic. Les avertissements clippy du workspace sont corrigés ou justifiés un par un.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-50.1 | la machine sous charge, une compilation en parallèle | les tests `project_actions_failure_keeps_code_duration_and_bounded_output`, `…_timeout_stops_the_owned_child`, `…_ready_wait_stops_at_a_finished_child`, `…_probe_finds_the_known_process_only` et `…_failure_between_setup_and_launch_starts_nothing` tournent | un SIGKILL au démarrage est écarté et retenté comme dans `project_actions_child_reaped_elsewhere_ends_signaled_with_a_diagnostic`, tout autre écart échoue avec son diagnostic |
| AC-50.2 | les tests de `review::publication::journal` | ils tournent vingt fois de suite avec toute la suite d’inser-agents | vingt passes sont vertes, ou la cause (état partagé, ordre d’exécution) est isolée et corrigée |
| AC-50.3 | `cargo clippy --workspace --all-targets` | il s’exécute sur le commit de clôture | aucun avertissement sans justification écrite à côté de son `allow` |

**SC-050 · Test mesurable** — Dix passes consécutives de `make check-mvp` sous charge, zéro échec intermittent. Le nombre de tentatives écartées est consigné.

**Dépendances** — Aucune externe.

**Preuve de clôture** — Réel : vrais processus sur Mac, journaux des dix passes, sortie clippy. Pas d’interface, donc pas de preuve FR et EN.

[Découpage](tasks.md#us50) · [Recette](quickstart.md#us50)

<a id="us51"></a>

## US51 · Confirmer un relais jusqu’au nouveau fil · P1 · a

En tant que développeuse bloquée par un quota, je veux aller de l’aperçu du relais jusqu’à la première réponse du moteur choisi afin de vérifier que la destination confirmée est celle qui répond.

**Pourquoi ce rang** — L’aperçu, son invalidation, l’annulation et la raison affichée pendant un tour sont prouvés à l’écran ([relay_preview.rs](../../../../crates/inser-agents-ui/src/thread/model_picker/relay_preview.rs)). La confirmation et l’ouverture du fil de destination n’ont jamais été jouées. C’est le dernier écart de [US04](../001-pilotage/spec.md#us04).

**FR-051** — La confirmation admet le relais une seule fois vers la destination affichée, puis montre le fil de destination avec sa provenance. Pendant un tour, elle reste indisponible avec sa raison et l’aperçu est relu à la fin du tour.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-51.1 | deux messages en file et le quota de A épuisé | je confirme l’aperçu vers B | un seul message part, vers B, dans le même fil ; les deux messages en file restent en pause jusqu’à « Reprendre ». Si je choisis un nouveau fil, il affiche sa provenance et A reste consultable sans nouveau tour |
| AC-51.2 | un tour en cours sur A | j’ouvre l’aperçu puis attends la fin du tour | la raison « l’agent travaille » est affichée, l’aperçu est relu à la fin et la confirmation devient possible sans rouvrir |
| AC-51.3 | la réponse d’admission perdue après le clic | je reviens sur la session | l’état est relu avant tout nouvel essai et aucun second relais ne part |

**SC-051 · Test mesurable** — Pour un changement de compte, un changement de moteur et un refus après quota, le destinataire observé à l’écran est celui confirmé, ou aucun envoi ne part.

**Dépendances** — Aucune pour la preuve sur harness simulé. En option, deux comptes ou deux moteurs fournisseurs autorisés sur un profil de recette (c).

**Preuve de clôture** — GPUI réel sur harness simulé, en français et en anglais. Un relais Codex vers Claude sur Kernel réel si des comptes d’essai sont fournis, sinon la ligne « fournisseur réel » reste « non vérifié ».

[Découpage](tasks.md#us51) · [Recette](quickstart.md#us51)

<a id="us52"></a>

## US52 · Remarques au clavier et fichier renommé · P1 · a + b

En tant que relectrice au clavier, je veux atteindre et gérer chaque remarque du lot et garder l’ancien chemin d’un fichier renommé afin que l’agent reçoive des ancrages exacts.

**Pourquoi ce rang** — Le lot de remarques fonctionne ([US10](../002-contexte-revue/spec.md#us10)). Deux écarts restent. Les cartes ne reçoivent pas le focus avec Tab. `FileChange` du contrat RPC 4 n’a pas d’ancien chemin ([contract.rs](../../../../crates/inser-agents/src/harness/contract.rs#L799-L807)), donc [code_lines.rs](../../../../crates/inser-agents/src/review/code_lines.rs#L148-L156) pose `old_path: None` pour un fichier venu du harness.

**FR-052** — Chaque carte est focalisable, modifiable, déplaçable et supprimable au clavier, avec un nom accessible complet. Une note sur un fichier renommé garde l’ancien et le nouveau chemin quand l’hôte les fournit, et affiche « ancien chemin inconnu » sinon.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-52.1 | trois notes dans le brouillon | je les parcours au clavier seul | chaque carte reçoit le focus dans l’ordre, ses actions sont annoncées et le focus revient à la source après une suppression |
| AC-52.2 | un fichier renommé et un hôte qui annonce l’ancien chemin | j’annote une plage du côté avant | la note porte l’ancien chemin pour le côté avant et le nouveau pour le côté après |
| AC-52.3 | un hôte qui n’annonce pas l’ancien chemin | j’annote un fichier renommé | la note indique « ancien chemin inconnu » et n’invente aucun chemin |

**SC-052 · Test mesurable** — Recette au clavier seul : trois notes, un renommage, un envoi unique. Zéro carte inaccessible.

**Dépendances** — AMONT-7 ([contrat proposé](contracts/amont-orcharness.md#amont-7)) pour AC-52.2 sur le vrai Kernel. AC-52.1 et AC-52.3 relèvent d’inser seul.

**Preuve de clôture** — GPUI réel FR et EN sur harness simulé pour le clavier. Double annonçant `oldPath` pour AC-52.2, puis Kernel candidat dès qu’AMONT-7 est servi.

[Découpage](tasks.md#us52) · [Recette](quickstart.md#us52)

<a id="us53"></a>

## US53 · Actions de projet sur de vrais processus · P1 · a

En tant que développeur, je veux lancer les actions de mon projet depuis inser sur de vrais processus afin de retrouver le même environnement dans chaque worktree.

**Pourquoi ce rang** — Le panneau « Actions du projet » est prouvé sur un hôte de fixture (`INSER_PROJECT_ACTIONS_RECIPE=fixture`). Le lancement réel n’est prouvé que par les tests d’inser-core. Si l’app se ferme entre la réponse de démarrage et le déclencheur de création, rien ne le rattrape. Tab est capté par le terminal. Voir [US20](../004-environnements/spec.md#us20) et [docs/actions-projet.md](../../../actions-projet.md).

**FR-053** — Depuis l’onglet Terminal, une action approuvée lance un vrai processus dans la racine de sa copie, avec suivi, arrêt ciblé et reçu. Un déclencheur de création manqué est signalé au retour, jamais rejoué seul.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-53.1 | deux worktrees d’un projet témoin avec `.inser/actions.json` | j’approuve et lance l’action `run` dans chacun | deux processus réels tournent chacun dans sa racine et l’arrêt de l’un laisse l’autre actif |
| AC-53.2 | l’app fermée entre la réponse de démarrage et le déclencheur de création | je rouvre la session | la ligne de l’action dit « Aucune tentative enregistrée pour cette copie » et « Lancer » la démarre, sans exécution automatique |
| AC-53.3 | le focus dans le panneau d’actions | j’utilise Tab et Maj+Tab | le focus parcourt les actions sans être capté par le terminal et un raccourci documenté le rend au terminal |

**SC-053 · Test mesurable** — Deux créations simultanées et un événement répété donnent exactement deux préparations réelles. Un échec sur A laisse B utilisable.

**Dépendances** — Aucune externe. Processus locaux sur Mac.

**Preuve de clôture** — GPUI réel FR et EN sur Kernel réel avec processus réels et un serveur témoin local. L’hôte de fixture ne compte pas.

[Découpage](tasks.md#us53) · [Recette](quickstart.md#us53)

<a id="us54"></a>

## US54 · Libérer une copie revérifiée par l’hôte · P1 · b

En tant que responsable de plusieurs essais, je veux libérer une copie propre et la voir disparaître afin de récupérer l’espace sans perdre un résultat.

**Pourquoi ce rang** — Aperçu, garde et menu séparé sont livrés ([US21](../004-environnements/spec.md#us21)). Le Kernel reçoit `taskId` seul et n’atteste ni la version de l’aperçu ni un contrôle exclusif ([docs/liberation-copie.md](../../../liberation-copie.md)). Inser conserve donc toujours la copie, ce qui est voulu mais ne libère jamais rien.

**FR-054** — Inser ne libère une copie que si l’hôte annonce un aperçu à jeton, les garanties d’exclusivité, de revérification et de conservation en cas d’écart, et un reçu. Sans cette annonce, le comportement actuel reste inchangé.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-54.1 | un Kernel candidat qui annonce le jeton et une copie propre archivée | je confirme la libération après l’aperçu | le dossier disparaît, le fil et le reçu restent, les autres copies restent actives |
| AC-54.2 | un fichier non suivi créé après l’aperçu | je confirme l’ancien écran | l’hôte conserve la copie, inser affiche l’écart et propose un nouvel aperçu |
| AC-54.3 | un Kernel 0.6.1 ou 0.6.8 sans annonce | je demande la libération | la copie est conservée avec l’explication actuelle et aucun appel de libération n’est émis |

**SC-054 · Test mesurable** — Sur Kernel candidat, pour une copie propre, une copie modifiée et un dossier direct, seule la première est libérée. Zéro appel de libération sur les paquets sans annonce.

**Dépendances** — AMONT-4 ([contrat proposé](contracts/amont-orcharness.md#amont-4)). Paquet Kernel candidat pour Mac.

**Preuve de clôture** — Kernel réel candidat, sans double. `git worktree list` et contenu du dossier avant et après. Captures FR et EN.

[Découpage](tasks.md#us54) · [Recette](quickstart.md#us54)

<a id="us55"></a>

## US55 · Vrais tickets et vrais avis système · P1 · c

En tant que développeuse, je veux préparer mon travail depuis mes vrais tickets et recevoir de vrais avis macOS afin de m’appuyer sur le Board au quotidien.

**Pourquoi ce rang** — Tâches, délégation, rappels et Board sont prouvés sur des sources simulées et un enregistreur d’avis ([US35](../006-activite/spec.md#us35), [US36](../006-activite/spec.md#us36)). La lecture réelle existe ([tickets.rs](../../../../crates/inser-core/src/backend/tickets.rs) : `gh api --method GET`, requêtes Linear constantes) et l’avis passe par `show_system_notification` ([notifications.rs](../../../../crates/inser-app/src/notifications.rs)). Rien de réel n’a été exercé.

**FR-055** — La lecture des tickets fonctionne sur un compte GitHub et un espace Linear d’essai sans aucune écriture chez le fournisseur. Les avis macOS respectent la permission accordée ou refusée et ouvrent la bonne demande.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-55.1 | un ticket ouvert dans un dépôt GitHub d’essai et une tâche Linear d’essai | je délègue le ticket GitHub après aperçu et date la tâche Linear | une seule session part, le ticket distant est inchangé à la relecture et la tâche datée ne lance rien |
| AC-55.2 | les notifications autorisées pour inser sur le Mac de recette | une permission attend sur une session non affichée | un avis macOS apparaît sans extrait sensible et son clic ouvre la bonne demande une seule fois |
| AC-55.3 | les notifications refusées dans Réglages Système | une échéance arrive | le Board la signale, aucun avis n’est retenté en boucle et l’état « avis refusés » est visible |

**SC-055 · Test mesurable** — Trois sources réelles (GitHub, Linear, locale) : zéro écriture fournisseur, un avis par événement, zéro avis après refus.

**Dépendances** — Compte GitHub d’essai et dépôt d’essai. Espace Linear d’essai et en-tête d’autorisation fourni explicitement. Mac de recette où le propriétaire autorise les notifications.

**Preuve de clôture** — Réel : comptes d’essai et avis macOS, en français et en anglais. Captures du Centre de notifications. Journal relu sans jeton ni extrait privé.

[Découpage](tasks.md#us55) · [Recette](quickstart.md#us55)

<a id="us56"></a>

## US56 · Publier une vraie PR en brouillon · P1 · c (+ b)

En tant que développeur, je veux publier mon brouillon de changements en PR GitHub depuis inser afin de ne plus passer par `gh` à la main.

**Pourquoi ce rang** — La publication est prouvée sur double : brouillon créé, réponse perdue puis retrouvée, PR existante ([publication.rs](../../../../crates/inser-agents/src/review/publication.rs)). Aucun `git push` réel n’est parti d’inser. Les deux PR réelles de la démonstration ont été créées par `gh`. [US14](../003-github/spec.md#us14) n’a été joué en réel qu’en public FR et privé EN. `changes.publish` est désactivé sur le profil.

**FR-056** — Sur un dépôt d’essai, la publication pousse une branche et crée une seule PR en brouillon, avec un reçu par étape. Avancer la branche et passer en prête restent indisponibles tant qu’aucune capacité ne les garantit.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-56.1 | un profil jetable où le propriétaire a activé `changes.publish`, et un dépôt d’essai | je publie le brouillon | le reçu distingue commit, push et PR, et la fiche lie l’URL relue sur github.com |
| AC-56.2 | le push réussi et la création de PR coupée | je reviens et reprends cette seule étape | aucun second commit ni push, une seule PR en brouillon |
| AC-56.3 | une PR d’essai publique et une privée | je joue « Préparer une correction » en français et en anglais sur chacune | les quatre combinaisons passent, sans commentaire public, push ou résolution sans accord |

**SC-056 · Test mesurable** — Une publication interrompue donne une branche, un commit initial et une seule PR en brouillon vérifiée. Matrice US14 jouée à 4 sur 4.

**Dépendances** — Compte GitHub d’essai, dépôts d’essai public et privé, accord du propriétaire pour activer `changes.publish` sur un profil jetable. AMONT-9 ([contrat proposé](contracts/amont-orcharness.md#amont-9)) seulement pour avancer la branche et passer en prête, hors clôture.

**Preuve de clôture** — Réel GitHub : URL des PR d’essai, état brouillon et tête relus par `gh pr view`. Captures FR et EN.

[Découpage](tasks.md#us56) · [Recette](quickstart.md#us56)

<a id="us57"></a>

## US57 · Vrai simulateur et vrai émulateur · P1 · c + a

En tant que développeuse d’app mobile, je veux réserver un vrai simulateur iOS ou un vrai émulateur Android depuis une session afin de joindre une capture qualifiée au fil.

**Pourquoi ce rang** — L’onglet Appareils, la réservation, la capture et la libération sont prouvés sur banc synthétique ([US26](../004-environnements/spec.md#us26)). `SimctlAdapter` et `AdbAdapter` sont installés par inser-app mais n’ont tourné qu’avec un exécuteur factice ([docs/appareils-virtuels.md](../../../appareils-virtuels.md)). Le marqueur `releasing_until` de [ledger.rs](../../../../crates/inser-core/src/backend/devices/ledger.rs) dure 300 s en heure murale et la documentation ne le décrit pas.

**FR-057** — Sur un Mac de recette équipé, inser liste, démarre, capture et libère un simulateur et un émulateur réels. L’échéance de libération ne dépend pas d’un saut d’horloge murale.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-57.1 | un simulateur iOS et un émulateur Android installés et éteints | je démarre chacun depuis deux sessions, ouvre une app et capture l’écran | chaque capture porte plateforme, version, app (« non vérifiée » sur iOS) et orientation, et aucune cible n’est partagée |
| AC-57.2 | un simulateur démarré par l’utilisateur hors d’inser | la session qui l’a utilisé le libère | il reste allumé, comme tout appareil libéré, et le dialogue l’a dit avant |
| AC-57.3 | un simulateur iOS réservé par ma session, et « Éteindre cet appareil » confirmé | une autre session, ou une autre fenêtre d’inser, demande la cible pendant l’arrêt | elle est refusée tant que l’outil n’a pas fini ; « Éteint » n’est dit que s’il est constaté, sinon la réservation est gardée avec le motif ; aucune autre cible n’est touchée. Un émulateur Android ne s’éteint pas depuis inser |

**SC-057 · Test mesurable** — Deux sessions, deux plateformes réelles : zéro double possession, deux preuves distinguables, simulateur de l’utilisateur toujours actif.

**Dépendances** — Xcode avec un runtime iOS, SDK Android avec une image d’émulateur, sur le Mac de recette. Levée par le propriétaire de la décision du 16 décembre qui excluait tout appareil réel. Les appareils physiques restent hors périmètre.

**Preuve de clôture** — Réel : `simctl` et `adb` avant et après, captures FR et EN, [docs/appareils-virtuels.md](../../../appareils-virtuels.md) mise à jour. Le correctif d’horloge se prouve aussi par test rouge puis vert.

[Découpage](tasks.md#us57) · [Recette](quickstart.md#us57)

<a id="us58"></a>

## US58 · Annuler et rétablir sur le vrai Kernel · P1 · b

En tant que développeuse, je veux annuler puis rétablir le dernier tour sur mon vrai harness afin de revenir sur un essai sans perdre mon brouillon.

**Pourquoi ce rang** — Annuler et rétablir ne marchent que sur le double exclusif ([US05](../001-pilotage/spec.md#us05)). Dans le contrat 0.6.1, `harness_undo_turn` et `harness_redo_turn` reçoivent `taskId` seul. L’hôte peut restaurer les fichiers et ne lie pas le sommet de l’historique à la demande. Inser n’émet donc aucun appel ([docs/annuler-un-tour.md](../../../annuler-un-tour.md)).

**FR-058** — Inser n’active Annuler et Rétablir que si l’hôte annonce un protocole qui vise le tour attendu, garantit l’exclusivité et déclare l’effet sur les fichiers. Sinon, « Récupérer mon dernier message » reste la seule voie.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-58.1 | un Kernel candidat qui annonce le protocole et trois tours | j’annule le dernier puis le rétablis | l’ordre des messages et l’empreinte des fichiers sont identiques, le brouillon en place est intact |
| AC-58.2 | un nouveau tour accepté depuis une autre fenêtre | je confirme l’annulation de l’ancien sommet | l’hôte refuse, inser relit le fil et rien n’est annulé |
| AC-58.3 | les paquets 0.6.1 et 0.6.8 | j’ouvre le menu du dernier message | seules les commandes de récupération sont proposées et aucun appel d’historique n’est émis |

**SC-058 · Test mesurable** — Sur Kernel candidat, un aller-retour restitue le même ordre et la même empreinte. Zéro annulation sur un sommet périmé.

**Dépendances** — AMONT-2 ([contrat proposé](contracts/amont-orcharness.md#amont-2)).

**Preuve de clôture** — Kernel réel candidat, moteur local déterministe accepté s’il est annoncé. Captures FR et EN.

[Découpage](tasks.md#us58) · [Recette](quickstart.md#us58)

<a id="us59"></a>

## US59 · Reprendre nativement une conversation importée · P1 · b + c

En tant que développeur qui arrive de la CLI Codex ou Claude, je veux reprendre une conversation importée dans son moteur afin de continuer sans recopier le contexte.

**Pourquoi ce rang** — L’import et la copie d’extraits sont prouvés ([US34](../006-activite/spec.md#us34)). `HostResumeContract` ([resume.rs](../../../../crates/inser-agents/src/persist/imports/resume.rs)) n’est déclaré par aucun hôte. La reprise native est toujours refusée.

**FR-059** — Inser propose « Reprendre dans le moteur » seulement si l’hôte déclare, pour ce fournisseur et ce compte, la réutilisation de l’identifiant externe et l’accord de l’hôte et du compte. La source reste inchangée.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-59.1 | un Kernel candidat qui déclare la reprise Codex et une conversation Codex importée | je la reprends | un tour démarre dans la même conversation côté moteur et la source CLI reste identique octet pour octet |
| AC-59.2 | un compte actif différent de celui de la conversation | je demande la reprise | elle est refusée avec le motif et la copie d’un extrait est proposée |
| AC-59.3 | la réponse de reprise perdue | je relance l’action | la session est relue par identifiant avant tout nouvel essai et aucune seconde reprise ne part |

**SC-059 · Test mesurable** — Trois conversations (deux Codex, une Claude) : reprise seulement là où l’hôte la déclare, empreintes des sources identiques avant et après.

**Dépendances** — AMONT-3 ([contrat proposé](contracts/amont-orcharness.md#amont-3)). Comptes Codex et Claude d’essai, car une reprise native exige le vrai moteur.

**Preuve de clôture** — Kernel candidat réel et moteur réel sur compte d’essai. Captures FR et EN. Empreintes des fichiers sources.

[Découpage](tasks.md#us59) · [Recette](quickstart.md#us59)

<a id="us60"></a>

## US60 · Session multi-dépôt attribuée par racine · P1 · b + a

En tant que développeuse qui modifie une API et son client, je veux démarrer une session sur les deux dépôts afin de décider et publier chaque changement dans le bon dépôt.

**Pourquoi ce rang** — C’est le seul 🔴 des tickets bureau. La logique par racine existe ([docs/racines-session.md](../../../racines-session.md)) mais `review_names_roots` renvoie `false` : dans RPC 4, `Card`, `Changes`, `AnswerCall` et `PublishCall` ne portent que la tâche ([contract.rs](../../../../crates/inser-agents/src/harness/contract.rs#L1057-L1064)). Le sélecteur natif de dossiers ne se pilote pas en recette.

**FR-060** — Le départ multi-dépôt s’ouvre seulement sur l’annonce d’un protocole d’attribution par racine. La recette fournit les dossiers sans sélecteur natif, par une voie compilée uniquement avec la feature `automation`.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-60.1 | un Kernel candidat qui annonce l’attribution et deux dépôts avec `src/index.rs` | j’approuve seulement le changement du premier | chaque carte et chaque fichier nomment leur racine, seule la racine autorisée est modifiée |
| AC-60.2 | un Kernel 0.6.1 ou 0.6.8 | j’ajoute un dossier | le refus actuel s’affiche avec ses choix et aucun `extraDirectories` n’est envoyé |
| AC-60.3 | une recette GPUI sous `automation` | un scénario fournit deux dossiers sans dialogue natif | le panneau des racines est identique au choix manuel et la voie est absente d’une build de production |

**SC-060 · Test mesurable** — Sur Kernel candidat, deux dépôts au même chemin relatif donnent deux diffs, deux décisions et zéro écriture croisée. Un seul dépôt garde le comportement actuel.

**Dépendances** — AMONT-1 ([contrat proposé](contracts/amont-orcharness.md#amont-1)). AC-60.2 et AC-60.3 relèvent d’inser seul.

**Preuve de clôture** — Kernel réel candidat, `git status` des deux dépôts avant et après, captures FR et EN.

[Découpage](tasks.md#us60) · [Recette](quickstart.md#us60)

<a id="us61"></a>

## US61 · Programmer sur l’hôte réel · P2 · b

En tant que développeur, je veux qu’une règle programmée lance vraiment son travail sur mon hôte afin de ne plus dépendre d’une démonstration.

**Pourquoi ce rang** — Règles, créneaux et heure d’été sont prouvés sur le double strict ([US40](../007-services/spec.md#us40)). `UpstreamHost` déclare l’admission indisponible : le service réel n’offre aucune admission idempotente relisible ([docs/regles-programmees.md](../../../regles-programmees.md), [schedule.rs](../../../../crates/inser-core/src/harness/schedule.rs)).

**FR-061** — Une occurrence ne démarre que si l’hôte admet un départ par clé idempotente et permet de relire ensuite si la clé a été admise. Sans cette garantie, la règle reste refusée avec sa raison.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-61.1 | un Kernel candidat avec admission idempotente, le service actif et une règle rapprochée | l’échéance survient interface fermée | une exécution démarre et son résultat et son coût connu sont visibles à la réouverture |
| AC-61.2 | le service redémarré pendant l’admission | le créneau est relu | la clé est retrouvée admise ou non, sans second départ |
| AC-61.3 | un Kernel sans la garantie | j’active la règle | elle est refusée avec la raison et rien n’est réservé |

**SC-061 · Test mesurable** — Trois créneaux réels rapprochés et une coupure du service : trois occurrences au plus, zéro doublon.

**Dépendances** — AMONT-5 ([contrat proposé](contracts/amont-orcharness.md#amont-5)).

**Preuve de clôture** — Kernel réel candidat et service réel. Journal des occurrences. Captures FR et EN.

[Découpage](tasks.md#us61) · [Recette](quickstart.md#us61)

<a id="us62"></a>

## US62 · Rattacher un hôte distant réel · P2 · à trancher + c

En tant que développeur avec deux Mac, je veux poursuivre depuis le second une session qui tourne sur le premier afin de suivre mon travail sans tout déplacer.

**Pourquoi ce rang** — Le domaine `inser.attach/1` est complet et prouvé sur doubles ([attachment.rs](../../../../crates/inser-core/src/harness/attachment/mod.rs), [docs/rattachement-agents.md](../../../rattachement-agents.md)). Le seul transport de production est `Unavailable`. Ni le Kernel ni Bash n’annoncent de rattachement distant.

**FR-062** — Un appareil associé relit et poursuit une session d’un hôte distant par un transport authentifié qui fournit l’identité de l’appareil, du compte et du type de client. Aucun ordre n’est mis en file hors ligne.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-62.1 | deux Mac avec des projets et des fils homonymes | le poste A poursuit le fil de B | journal et réponses viennent de B, dossiers et processus restent sur B |
| AC-62.2 | le réseau coupé pendant un envoi | je reviens | l’effet est marqué incertain et rapproché par reçu, jamais renvoyé automatiquement |
| AC-62.3 | l’appareil A révoqué sur B | A se reconnecte | le rattachement est refusé, le cache de A est purgé et le travail de B continue |

**SC-062 · Test mesurable** — Sur deux Mac réels, zéro message vers une autre session et zéro tour ajouté par reconnexion. Un appareil révoqué ne reçoit plus rien.

**Dépendances** — Choix d’architecture à trancher ([étude](research.md#transport-distant)) : le service d’inser expose le contrat (a) ou orcharness sert le transport (b, AMONT-6). Second Mac sur un réseau privé.

**Preuve de clôture** — Réel sur deux Mac, client de bureau et client Web dédié, en français et en anglais.

[Découpage](tasks.md#us62) · [Recette](quickstart.md#us62)

<a id="us63"></a>

## US63 · Missions : canal client et contrat parent · P2 · b

En tant que coordinateur d’une mission, je veux qu’inser annonce ce qu’il sait décider et ne montre que les commandes servies afin d’approuver une révision sans appel mort.

**Pourquoi ce rang** — Le contrat 0.6.1 expose `harness_mission_state` et `harness_mission_decide`, et inser lit la vue projetée réelle. Trois manques restent. `CLIENT_MISSION_FEATURES` ([operator.rs](../../../../crates/inser-agents/src/review/missions/operator.rs#L38-L39)) n’est annoncé par aucune connexion. Le contrat parent [DEV-TOAUTH-33](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-TOAUTH-33) n’est pas servi. L’assemblage et le budget partagé de DEV-INS-7 visent des méthodes retirées du RPC. L’option `missions` est désactivée sur le profil.

**FR-063** — Inser annonce ses capacités de mission à la connexion quand l’hôte sait les recevoir. Il n’affiche budget partagé et assemblage que si les méthodes correspondantes sont annoncées.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-63.1 | un Kernel candidat qui reçoit les capacités du client | je me connecte | l’hôte confirme `missionRevisionApproval` et `missionSnapshot` et la carte de révision s’affiche dans le fil du coordinateur |
| AC-63.2 | un Kernel 0.6.1 ou 0.6.8 | j’ouvre l’onglet Mission | budget et assemblage sont absents avec leur raison et aucune méthode retirée n’est appelée |
| AC-63.3 | une révision déjà approuvée depuis un autre poste | je tente une seconde approbation | le refus de l’hôte s’affiche et une seule décision est enregistrée |

**SC-063 · Test mesurable** — Une approbation unique sur Kernel candidat, option `missions` activée sur un profil jetable. Zéro appel de méthode retirée.

**Dépendances** — AMONT-8 ([contrat proposé](contracts/amont-orcharness.md#amont-8)), qui doit réutiliser DEV-TOAUTH-33 plutôt que le doubler.

**Preuve de clôture** — Kernel réel candidat, captures FR et EN.

[Découpage](tasks.md#us63) · [Recette](quickstart.md#us63)

<a id="us64"></a>

## US64 · Mise à jour propre sur un vrai paquet · P1 · a + c

En tant qu’utilisateur, je veux qu’une mise à jour d’inser remplace l’app sans laisser de traces ni perdre mon profil afin de faire confiance au canal.

**Pourquoi ce rang** — `swap.sh` conserve un lien `.child.<pid>` vers `/dev/null` quand un lanceur est en retard ([swap.sh](../../../../crates/inser-core/src/app_update/swap.sh#L351-L387)). `cleanup()` de [mod.rs](../../../../crates/inser-core/src/app_update/mod.rs#L718-L736) ne retire que `.part`, `.staging` et `.trash-*`. Le remplacement n’a jamais été essayé sur un vrai paquet publié.

**FR-064** — Le dossier de mise à jour ne garde aucun témoin d’une transaction terminée. Le remplacement est prouvé entre deux versions signées et publiées.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-64.1 | un témoin `.child.<pid>` d’une transaction dont le processus n’existe plus | inser démarre | le témoin est supprimé, alors qu’un témoin d’un processus vivant est gardé |
| AC-64.2 | deux versions signées publiées sur un canal de test | je mets à jour depuis l’app | la nouvelle version démarre, l’ancienne est retirée, profil et autorisations sont conservés |
| AC-64.3 | un remplacement qui échoue | je relance | la version précédente revient et le retour arrière est signalé une fois |

**SC-064 · Test mesurable** — Trois mises à jour successives : zéro fichier résiduel dans le dossier de mise à jour, zéro perte de profil.

**Dépendances** — US49 pour des bundles signés. Canal de publication de test, avec autorisation explicite de publier.

**Preuve de clôture** — Test rouge puis vert pour AC-64.1. Réel pour AC-64.2 et AC-64.3 sur une copie isolée, avis de mise à jour capturé en français et en anglais.

[Découpage](tasks.md#us64) · [Recette](quickstart.md#us64)

<a id="us65"></a>

## US65 · Génération du propriétaire publiée · P2 · a

En tant qu’utilisateur qui garde plusieurs fenêtres ouvertes, je veux que chaque fenêtre sache que le service a changé de propriétaire afin de ne jamais agir sur un état périmé.

**Pourquoi ce rang** — Le service gère une génération et un jeton par propriétaire ([service.rs](../../../../crates/inser-core/src/harness/service.rs)). La campagne a relevé que la génération n’est pas publiée aux clients et qu’un client lecteur a continué après perte puis reprise de la propriété, sans reconnexion. Constat à reproduire avant correction.

**FR-065** — Chaque client connaît la génération qui le sert. Un changement de génération impose une reconnexion explicite et une relecture avant toute action, y compris pour un lecteur.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-65.1 | un écrivain et un lecteur rattachés | le propriétaire est tué puis relancé | les deux clients signalent le service relancé, relisent le journal et le lecteur reste lecteur |
| AC-65.2 | un lecteur qui n’a pas encore relu | il affiche une demande | la vue indique « à relire » au lieu d’un état ancien |
| AC-65.3 | une simple coupure du socket sans changement de génération | le client se reconnecte | le rattrapage borné des événements suffit, sans nouvelle génération |

**SC-065 · Test mesurable** — Cinq arrêts et relances : cinq changements vus par chaque client, zéro action sur une génération ancienne.

**Dépendances** — Aucune externe.

**Preuve de clôture** — Test rouge puis vert, service réel sur Kernel réel, avis capturé en français et en anglais.

[Découpage](tasks.md#us65) · [Recette](quickstart.md#us65)

<a id="us66"></a>

## US66 · Squash : tête changée et titre long · P2 · a

En tant que mainteneuse, je veux voir que la branche a bougé pendant que je relis le récapitulatif de squash afin de ne pas confirmer un écran périmé.

**Pourquoi ce rang** — Un push pendant que le récapitulatif est ouvert n’est traité qu’à la confirmation (`HeadChanged`, [squash.rs](../../../../crates/inser-agents/src/review/panel/squash.rs)). Un titre très long est tronqué en fin. Le refus est sûr mais tardif ([US17](../003-github/spec.md#us17)).

**FR-066** — Le récapitulatif relit la tête quand la fenêtre revient au premier plan et sur demande, au plus une fois toutes les 30 s et jamais en arrière-plan, et se périme avant le clic. Le titre se lit en entier, avec un nom accessible complet.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-66.1 | le récapitulatif ouvert et un push arrivé sur la branche | je reviens sur la fenêtre ou choisis « Relire la tête » | le récapitulatif passe en « périmé » avec « Relire la pull request liée » et la confirmation est désactivée |
| AC-66.2 | un titre de 300 caractères | j’ouvre le récapitulatif dans une petite fenêtre | le titre entier est lisible et le nom accessible le contient en entier |
| AC-66.3 | la relecture impossible faute de réseau | le récapitulatif reste ouvert | l’état « non vérifié » est affiché et la confirmation reste soumise au refus `HeadMismatch` de la forge |

**SC-066 · Test mesurable** — Un push pendant le récapitulatif est signalé à la première relecture (retour sur la fenêtre ou « Relire la tête », 30 s au moins entre deux). Zéro lecture sans geste. Zéro fusion sur une tête non relue : la garde à l’envoi relit toujours la tête.

**Dépendances** — Compte GitHub d’essai pour la preuve réelle, partagé avec US56.

**Preuve de clôture** — GPUI FR et EN sur double, puis une PR d’essai réelle.

[Découpage](tasks.md#us66) · [Recette](quickstart.md#us66)

<a id="us67"></a>

## US67 · Inventorier les noms historiques · P2 · a

En tant que mainteneur, je veux savoir pourquoi chaque occurrence de l’ancien nom `termorcharness` reste afin qu’aucune nouvelle ne réapparaisse dans un texte visible.

**Pourquoi ce rang** — [DEV-INS-16](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-16) a validé AC1 à AC4. AC5 reste partiel : la campagne compte 942 occurrences justifiées (historique, protocoles, mocks dont dépendent les E2E). Le 17 décembre, `rg -c -i termorcharness` relève 834 lignes : l’écart de méthode est à fixer dans l’inventaire.

**FR-067** — Les occurrences restantes sont classées dans un inventaire versionné. Un contrôle refuse toute occurrence nouvelle hors des catégories admises.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-67.1 | l’inventaire versionné | je le compare à une recherche sur le commit | chaque occurrence appartient à une catégorie justifiée |
| AC-67.2 | une nouvelle occurrence dans un texte visible | le contrôle tourne | il échoue en nommant le fichier et la ligne |
| AC-67.3 | Réglages › Développement en français et en anglais | je relis l’écran | aucun ancien nom n’est visible |

**SC-067 · Test mesurable** — Zéro occurrence non classée. Contrôle rouge sur un cas témoin puis vert.

**Dépendances** — Aucune externe.

**Preuve de clôture** — Contrôle rejoué, captures FR et EN de Réglages › Développement.

[Découpage](tasks.md#us67) · [Recette](quickstart.md#us67)

<a id="extension-17-decembre"></a>

## Extension du 17 décembre · restes relevés à la relecture

Le 17 décembre, les preuves de la campagne ont été relues critère par critère, ticket par ticket. Sur les 62 tickets de bureau, 6 sont verts au sens strict, 46 partiels et 10 rouges. Dans le journal de campagne, « recette réelle » désigne souvent la vraie application à l’écran sur harness simulé, et le moteur reste simulé même sur un vrai Kernel. Quatre tickets ont été clos (DEV-INS-13, 14, 31 et 33). Trente-cinq autres gardaient un reste qu’aucune des US49 à US67 ne reprenait. Les US68 à US93 les ajoutent au lot, avec les mêmes catégories et les mêmes règles de preuve. La mesure de stabilité de la suite et le détail par ticket sont dans l’[étude](research.md#relecture-du-17-decembre).

| Ticket | Reste repris | US |
|---|---|---|
| [DEV-INS-3](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-3) | Canal vide vu seulement sur catalogue simulé (`INSER_MOCK_APP_UPDATE=empty`) ; rejouer avec un vrai catalogue absent ou sans entrée pour la cible. | [US68](#us68) |
| [DEV-INS-5](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-5) | Aucune publication réelle suivie d’une recherche manuelle chronométrée ; délai d’apparition et plafond de 60 requêtes par heure jamais mesurés en réel. | [US68](#us68) |
| [DEV-INS-10](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-10) | Refus (dossier frère, lien sortant, délai) et changement de famille après relance prouvés seulement sous doubles ; aucun comptage d’envois sur vrai daemon. | [US69](#us69) |
| [DEV-INS-11](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-11) | Dérive contre `v0.4.0` rouge depuis int52, cause inconnue ; aucune comparaison avant et après avec un termorcharness installé. | [US70](#us70) |
| [DEV-INS-12](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-12) | Démarrage en ligne et hors ligne d’un 0.2.x installé avant la mise à jour, et son rôle de repli, prouvés seulement sur double. | [US70](#us70) |
| [DEV-INS-15](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-15) | Deuxième épingle réelle, échecs réseau réels, retour arrière après un Kernel qui ne démarre pas et reprise de sessions Bash jamais prouvés hors doubles. | [US71](#us71) |
| [DEV-INS-25](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-25) | Moteur non pilotable, tour remplacé et réponse perdue prouvés seulement sur harness simulé ; aucun fournisseur réel. | [US72](#us72) |
| [DEV-INS-26](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-26) | Remplacement concurrent et coupure seulement sur double ; note de révision jamais relue après redémarrage sur vrai Kernel. | [US72](#us72) |
| [DEV-INS-27](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-27) | Aucune mesure d’un vrai moteur après réduction : gain chiffré et essai mesuré prouvés seulement sur double. | [US72](#us72) |
| [DEV-INS-30](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-30) | Variante servie seulement par le double ; sur vrai hôte, texte récupéré sans préfixe de conversation ni copie de fichiers. | [US73](#us73) |
| [DEV-INS-32](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-32) | Homonymes, citation partielle, source archivée ou privée et référence périmée prouvés seulement en tests ; dispense d’accord non jouée en anglais. | [US74](#us74) |
| [DEV-INS-35](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-35) | Suggestion automatique de la PR d’une branche suivie jamais vérifiée sur un vrai dépôt ; forks et relance hors ligne seulement sur forge simulée. | [US75](#us75) |
| [DEV-INS-36](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-36) | Contrôle requis en échec, alerte unique, changement de tête, quota et arrêt des lectures jamais joués sur un vrai dépôt. | [US75](#us75) |
| [DEV-INS-37](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-37) | Filtre sur quatre types de retours, pagination coupée, fil résolu à distance et ligne renommée jamais joués sur un vrai dépôt. | [US75](#us75) |
| [DEV-INS-40](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-40) | Approbation, changements demandés, droits manquants, ligne obsolète et accusé perdu seulement sur double ; un second compte d’essai est indispensable. | [US76](#us76) |
| [DEV-INS-42](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-42) | Aucun changement de base ni PR enfant sur une vraie forge ; pile de trois couches et cycles prouvés seulement sur double. | [US77](#us77) |
| [DEV-INS-46](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-46) | Fiche jamais jouée dans l’app sur deux vrais worktrees, liens non ouverts, relecture à la fermeture d’un terminal sans test. | [US78](#us78) |
| [DEV-INS-47](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-47) | Moteur non livré avec l’app, `--preview-engine` obligatoire ; repli externe et image figée jamais joués en réel. | [US79](#us79) |
| [DEV-INS-48](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-48) | Enregistrement APNG non rejoué en réel, valeur de champ visible dans les pixels, ligne console mal alignée. | [US79](#us79) |
| [DEV-INS-49](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-49) | Sélecteur de fenêtres macOS et permissions réelles jamais exercés ; tout repose sur `SyntheticPicker`. | [US80](#us80) |
| [DEV-INS-51](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-51) | Vue ancienne, refus moteur et coupure prouvés seulement sur transport double ; arrêt depuis la vue du tour 4 jamais rejoué réellement. | [US81](#us81) |
| [DEV-INS-52](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-52) | Coupure après arrêt global et reconnexion en lecture seule seulement sur double ; pause vue d’une autre fenêtre seulement en test. | [US81](#us81) |
| [DEV-INS-53](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-53) | Aucun essai sur vrai Kernel ; aucun contrôle lié à une révision, donc objectif atteint toujours « À vérifier » ; `goal_tracks` en mémoire seulement. | [US82](#us82) |
| [DEV-INS-54](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-54) | Trois moteurs et échec suivi d’une reprise ciblée jamais exercés sur Kernel réel ; fournisseurs simulés seulement. | [US83](#us83) |
| [DEV-INS-55](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-55) | Résultats de test issus de la fixture, `goal.checked` sans lien entre arbre et commit, trois essais et échec seulement sur double, aucun prix réel. | [US82](#us82) |
| [DEV-INS-56](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-56) | Application réelle bloquée faute d’application conditionnelle et idempotente côté Kernel ; deux fenêtres et accusé coupé jamais pilotés à l’écran. | [US84](#us84) |
| [DEV-INS-57](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-57) | T165 non faite : aucun hôte réel ne matérialise l’assemblage ; coupure après création et borne non pilotées à l’écran ; aucun vrai contrôle exécuté. | [US85](#us85) |
| [DEV-INS-61](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-61) | Outils par session « inconnus » faute de découverte Kernel ; conflit et panne du serveur seulement sur doubles ; état MCP absent du fil. | [US86](#us86) |
| [DEV-INS-62](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-62) | Aucun vrai serveur, navigateur ni Kernel exercé ; formulaire, aperçu et insertion jamais joués à l’écran ; annulation, expiration et révocation seulement en tests. | [US87](#us87) |
| [DEV-INS-65](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-65) | Aucun connecteur ni point d’entrée réel : en production toute livraison est refusée et l’éditeur de règles ne s’ouvre pas. | [US88](#us88) |
| [DEV-INS-66](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-66) | Aucun assistant tiers réel branché et aucune session de Kernel réel exposée ; commande client encore `nc -U`. | [US89](#us89) |
| [DEV-INS-67](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-67) | Rien joué sur vrai Kernel, arrêt non atomique, demandes et droits perdus au redémarrage, provenance absente du fil. | [US90](#us90) |
| [DEV-INS-70](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-70) | Conflit, source manquante et retrait d’accès prouvés par tests seulement ; aucun parcours applicatif ne met deux utilisateurs sur une bibliothèque. | [US91](#us91) |
| [DEV-INS-71](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-71) | Aucun document issu d’un vrai tour ; recette EN incomplète ; refus et notes non joués à l’écran ; documentation du transfert périmée. | [US92](#us92) |
| [DEV-INS-72](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-72) | Aucun service de partage : liens lisibles seulement par le lecteur simulé local ; commentaire, v3 et révocation en saisie non joués à l’écran. | [US93](#us93) |

| Histoire | Priorité | Catégorie | Dépendance externe |
|---|---|---|---|
| [US68 · Voir une publication réelle et un canal réellement vide](#us68) | P1 | a + c | Publication autorisée, canal de test partagé avec US64 |
| [US69 · Refus de profil sur vrai daemon](#us69) | P1 | a | Aucune externe |
| [US70 · Compatibilité historique RPC 2 prouvée ou retirée](#us70) | P2 | a | Décision sur v0.4.0, source du paquet 0.2.x |
| [US71 · Passer réellement à une deuxième épingle du Kernel](#us71) | P1 | a + c | Release orcharness publiée après 0.6.1 |
| [US72 · Guider, décider le plan et réduire sur le vrai Kernel en cas d’échec](#us72) | P1 | a + c | Moteur qui mesure, choix du cas non pilotable |
| [US73 · Variante depuis un message sur un hôte qualifié](#us73) | P2 | b | AMONT-10, Kernel candidat |
| [US74 · Citations exactes sur le vrai Kernel et une forge d’essai](#us74) | P1 | a + c | Dépôt GitHub d’essai modifiable par le propriétaire |
| [US75 · Lier, suivre et lire une PR sur un vrai dépôt](#us75) | P1 | c + a | Compte et dépôt GitHub d’essai, règle de protection |
| [US76 · Trois verdicts de revue avec un second compte](#us76) | P1 | c | Second compte GitHub d’essai, accord de publication |
| [US77 · Lire une pile de trois PR sur GitHub](#us77) | P2 | c + a | Compte et dépôt GitHub d’essai, trois PR |
| [US78 · Ports de deux worktrees joués dans l’app](#us78) | P1 | a | Aucune externe |
| [US79 · Moteur d’aperçu fourni et preuve web rejouée](#us79) | P2 | à trancher + c | Décision sur le moteur, moteur sur le Mac de recette |
| [US80 · Sélecteur de fenêtres macOS et permission réels](#us80) | P1 | c | Mac autorisé, deux écrans, permission système |
| [US81 · Arrêt ciblé et départs du plan sûrs en cas d’échec réel](#us81) | P1 | a | Aucune externe, profil sans commande de plan à identifier |
| [US82 · Objectif et preuves d’essai liés à une révision réelle](#us82) | P1 | b + a | AMONT-11, Kernel candidat, `runtime.goal` activé |
| [US83 · Comparer trois moteurs et reprendre un essai sur le vrai Kernel](#us83) | P1 | a | Aucune externe, comptes fournisseurs en option |
| [US84 · Appliquer un essai retenu sur le vrai Kernel](#us84) | P1 | b + a | AMONT-12, Kernel candidat |
| [US85 · Assembler des contributions sur un hôte réel](#us85) | P2 | b + a | Décision US63, puis AMONT-13 et Kernel candidat |
| [US86 · Outils MCP réellement disponibles dans une session](#us86) | P2 | b + a | AMONT-14 pour les outils, le reste inser seul |
| [US87 · Autoriser un vrai connecteur et insérer son prompt](#us87) | P1 | a + c | Serveur MCP de recette exigeant une autorisation |
| [US88 · Déclencher un travail depuis un vrai événement](#us88) | P2 | à trancher + c | Point d’entrée à trancher, compte GitHub d’essai |
| [US89 · Serveur MCP lu par un vrai assistant sur un vrai Kernel](#us89) | P2 | a + c | Compte d’essai d’un assistant tiers, Kernel réel |
| [US90 · Actions MCP sur le vrai Kernel, arrêt ciblé et provenance](#us90) | P2 | b + a | AMONT-15, décision sur la persistance des demandes |
| [US91 · Bibliothèque : conflit, source manquante et retrait d’accès à l’écran](#us91) | P2 | a + c | Cadre multi-auteur à trancher, second profil |
| [US92 · Document interactif produit par un vrai tour](#us92) | P2 | a + c | Format de production à trancher, Kernel réel |
| [US93 · Partager une version avec un invité réel](#us93) | P2 | à trancher + c | Service de partage à trancher, second poste |

<a id="us68"></a>

## US68 · Voir une publication réelle et un canal réellement vide · P1 · a + c

En tant qu’utilisateur d’une version publiée, je veux que « Rechercher une mise à jour » dise vrai juste après une publication et sur un canal sans version afin de ne jamais lire « À jour » à tort.

**Reprend** — [DEV-INS-3](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-3) · [DEV-INS-5](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-5)

**Pourquoi ce rang** — Le statut « canal vide » distinct de « À jour » et la lecture des catalogues à l’origine (API GitHub) avec repli CDN marqué « non confirmé » sont livrés et testés ([mod.rs](../../../../crates/inser-core/src/app_update/mod.rs), [tests.rs](../../../../crates/inser-core/src/app_update/tests.rs), règle décrite dans [RELEASE.md](../../../../RELEASE.md)). Les captures FR et EN du canal vide et de la propagation tournent avec `INSER_MOCK_APP_UPDATE` ([app_update.rs](../../../../crates/inser-agents/src/app_update.rs)), donc sur catalogue simulé. Aucune publication réelle n’a été suivie d’une recherche chronométrée : [RELEASE.md](../../../../RELEASE.md) le note encore comme « reste à faire ». Le dépôt lu par l’app est fixé dans le code (`CATALOG_REPOSITORY`, `makescape/inser-releases`).

**FR-068** — Sur le vrai catalogue, un canal sans fichier ou sans entrée pour la cible affiche « aucune version dans ce canal », et une version publiée est proposée par la recherche manuelle en 30 s au plus, ou l’interface dit qu’elle attend la propagation.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-68.1 | un canal réel dont le catalogue est absent de `main` ou sans entrée pour `aarch64-apple-darwin`, sans `INSER_MOCK_APP_UPDATE` | je choisis ce canal puis lance « Rechercher une mise à jour » | la ligne d’état et la recherche disent « aucune version dans ce canal », sans pastille, et jamais « À jour » |
| AC-68.2 | un inser publié ouvert sur un canal, et `bun scripts-release.ts publish` ou `promote` qui vient de rendre la main | je lance « Rechercher une mise à jour » | la nouvelle version est proposée en 30 s au plus après la fin du commit, ou la recherche affiche « GitHub n’a pas confirmé le dernier catalogue… » au lieu de « À jour » |
| AC-68.3 | le plafond de 60 requêtes par heure de l’API GitHub réellement atteint depuis l’adresse du poste | je relance la recherche | la copie du CDN est lue avec le marquage « non confirmé », l’API n’est plus interrogée avant l’heure de reprise annoncée et aucun « À jour » n’est affiché |

**SC-068 · Test mesurable** — Trois publications ou promotions réelles chronométrées : pour chacune, délai entre la fin de `publish` et la proposition à l’écran inférieur ou égal à 30 s, ou message de propagation affiché. Zéro « À jour » sur un canal vide ou non confirmé, en français et en anglais.

**Dépendances** — Autorisation explicite de publier, partagée avec US64 (canal de publication de test). Point à trancher : l’app lit `makescape/inser-releases` en dur, donc la recette exige soit une publication réelle sur ce dépôt (canal Dernière par exemple), soit un canal de test isolé qu’inser sait lire, à décider avec US64. La signature Developer ID (US49) n’est pas requise : seule l’apparition de la version est mesurée, l’installation relève de US64.

**Preuve de clôture** — Réel : vraie publication sur un vrai dépôt GitHub, horodatage de fin de `publish` et capture horodatée de la proposition, `evidence.json` sans mode « mock », captures FR et EN du canal vide réel et de l’état « non confirmé ». Les captures `c3-channel-*`, `c5-*` et `int23-propag-*` sur catalogue simulé ne suffisent pas.

[Découpage](tasks.md#us68) · [Recette](quickstart.md#us68)

<a id="us69"></a>

## US69 · Refus de profil sur vrai daemon · P1 · a

En tant que développeur qui rejoue des scénarios en parallèle, je veux que chaque refus de profil soit prouvé sur un vrai daemon afin qu’aucun tour ne parte vers un dossier qui n’est pas celui de la famille active.

**Reprend** — [DEV-INS-10](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-10)

**Pourquoi ce rang** — Le contrôle du dossier annoncé avant chaque morceau est livré : `checkProfilePath` et la porte d’époque dans [run.ts](../../../../e2e/run.ts), la commande `harness_test_profile` dans [automation.rs](../../../../crates/inser-app/src/automation.rs), l’état dans [e2e_profile.rs](../../../../crates/inser-core/src/harness/e2e_profile.rs). Isolation, contrôle réel par famille (0.2.23, 0.6.1, 0.6.8, repli Bash vers Kernel) et relance sur la même famille sont prouvés sur vrais daemons le 15 décembre. Les refus (dossier frère, lien sortant, délai dépassé) et le changement de famille après relance ne le sont que dans [run.test.ts](../../../../e2e/run.test.ts) sous doubles.

**FR-069** — Sur un vrai daemon, un dossier frère, un lien sortant ou une réponse hors délai arrêtent le scénario avant tout tour, et après un changement de famille la réponse de l’ancienne connexion n’autorise aucun envoi.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-69.1 | un vrai Kernel 0.6.1 lancé avec `ORCHARNESS_KERNEL_DATA` sur le dossier `orcharness-bash` du même scénario, puis sur un profil attendu remplacé par un lien vers un dossier hors de la racine | le lanceur vérifie le profil avant le premier morceau | le scénario s’arrête avec la famille, l’attendu et le chemin reçu, zéro `run_flow` et l’empreinte des fichiers témoins hors du profil actif inchangée |
| AC-69.2 | un vrai daemon suspendu (`SIGSTOP`) avant sa réponse à `harness_status` | le temps restant du scénario s’écoule | le scénario s’arrête sur « délai de contrôle du profil dépassé », zéro `run_flow`, aucun dossier extérieur nettoyé |
| AC-69.3 | un scénario réel sur le paquet 0.6.8 démarré en Kernel puis basculé en Bash par Réglages et relancé | le morceau suivant doit partir | la réponse de l’ancienne époque est refusée, le profil `orcharness-bash` est relu sous une époque plus récente avant tout envoi et le changement de famille figure au rapport |

**SC-069 · Test mesurable** — Cinq cas refusés en réel (frère, lien sortant, extérieur, réponse absente, délai) sur deux familles : zéro envoi pour chacun, empreintes des témoins identiques, puis un tour réussi après une relance valide. Deux scénarios simultanés sans journal ni verrou partagé.

**Dépendances** — Aucune externe. Les paquets 0.2.23, 0.6.1 et 0.6.8 de la campagne suffisent. Point à trancher : le tour réussi après relance passe par le moteur Codex local hors ligne des scénarios réels, un double de moteur ; le propriétaire dit si cela suffit, puisque le critère compte les envois et non la réponse du modèle.

**Preuve de clôture** — Réel : résultats par famille rédigés comme preuve de clôture (cas, famille, attendu, reçu, nombre d’envois, empreintes avant et après), joints à DEV-INS-10. Les tests Bun sous doubles de [run.test.ts](../../../../e2e/run.test.ts) ne suffisent pas. Pas d’interface nouvelle, donc pas de capture FR et EN.

[Découpage](tasks.md#us69) · [Recette](quickstart.md#us69)

<a id="us70"></a>

## US70 · Compatibilité historique RPC 2 prouvée ou retirée · P2 · a

En tant qu’utilisateur qui garde un termorcharness 0.2.x, je veux qu’inser le démarre et l’affiche comme avant afin que le passage à orcharness ne me prive pas de mon paquet de repli.

**Reprend** — [DEV-INS-11](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-11) · [DEV-INS-12](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-12)

**Pourquoi ce rang** — Le client bilingue RPC 2 et RPC 4 est livré et testé ([contract.rs](../../../../crates/inser-agents/src/harness/contract.rs), [client.rs](../../../../crates/inser-agents/src/harness/client.rs)), et un 0.2.23 compilé localement a tourné pendant la campagne. Trois écarts restent. La comparaison au contrat `v0.4.0` demandée par DEV-INS-11 est rouge depuis int52, cause non consignée, alors que 0.6.1 et 0.6.8 passent ([drift_tests.rs](../../../../crates/inser-agents/src/harness/drift_tests.rs)). Aucune comparaison avant et après n’existe avec un termorcharness installé. Le démarrage en ligne et hors ligne d’un 0.2.x installé avant la mise à jour, et son rôle de repli (`restore_fallback` dans [package.rs](../../../../crates/inser-core/src/harness/package.rs)), ne sont prouvés que sur double, le catalogue historique signé étant vide.

**FR-070** — La garde de dérive couvre chaque contrat qu’elle prétend couvrir, ou le critère historique est retiré par écrit. Un 0.2.x installé avant la mise à jour démarre en ligne et hors ligne, reprend sa place de repli et s’affiche comme avec l’inser précédent.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-70.1 | un dépôt orcharness au tag `v0.4.0` désigné par `ORCHARNESS_DIR` | `cargo test -p inser-agents drift` s’exécute | la comparaison tourne et passe, ou `v0.4.0` est retiré des contrats comparés avec sa justification écrite dans `drift_tests.rs` et la décision du propriétaire, 0.6.1 et 0.6.8 restant verts |
| AC-70.2 | un profil jetable dont `current.txt` désigne un termorcharness 0.2.x et un paquet tiers orcharness actif | je retire le paquet tiers puis démarre inser en ligne, puis hors ligne | le 0.2.x démarre les deux fois, sans erreur de catalogue, ses sessions se relisent et il reste le repli désigné |
| AC-70.3 | le même profil 0.2.x ouvert avec l’inser précédent puis avec `main` | je compare la page d’un moteur à copie gérée, la mise à jour d’un moteur et un message avec pièces jointes | les captures FR et EN sont identiques, hors écarts listés et justifiés |

**SC-070 · Test mesurable** — Garde de dérive verte sur chaque contrat comparé, zéro saut. Deux démarrages réels du 0.2.x (en ligne, hors ligne) et un retour au repli réussis. Trois écrans comparés avant et après en FR et EN, zéro écart non justifié.

**Dépendances** — Décision du propriétaire : réparer la comparaison à `v0.4.0` ou retirer explicitement ce critère historique de DEV-INS-11, aucune version distribuée par inser n’étant une 0.4.x. Point à trancher : le catalogue `makescape/termorcharness-releases` ne sert plus de paquet (vide, et 404 relevé le 17 décembre, à reconfirmer) ; le 0.2.x « installé avant » sera un 0.2.23 compilé depuis son tag et posé par `current.txt`, sauf si le propriétaire fournit un profil historique réel. Lié à DEV-INS-13 pour la reprise RPC 2 vers Kernel, hors de cette US.

**Preuve de clôture** — Test de dérive rejoué sur chaque tag retenu, ou retrait justifié et accepté. Réel : vrai processus 0.2.x sur profil jetable, en ligne et hors ligne, journal de démarrage, captures avant et après en FR et EN. La validation sur catalogue historique simulé de la campagne (I12-C02) ne suffit pas.

[Découpage](tasks.md#us70) · [Recette](quickstart.md#us70)

<a id="us71"></a>

## US71 · Passer réellement à une deuxième épingle du Kernel · P1 · a + c

En tant qu’utilisateur sur Mac, je veux que la version suivante d’inser change le Kernel épinglé sans perdre mes sessions Kernel et Bash afin de recevoir les mises à jour du harness sans geste manuel.

**Reprend** — [DEV-INS-15](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-15)

**Pourquoi ce rang** — L’épingle 0.6.1 (`pinned_kernel_for` dans [package.rs](../../../../crates/inser-core/src/harness/package.rs)) s’installe sur profil vierge et se relance hors ligne, prouvé en réel le 15 décembre. La politique « le Kernel évolue avec inser » et la procédure de changement d’épingle sont dans [RELEASE.md](../../../../RELEASE.md). Le passage 0.6.1 vers 0.6.2, les échecs réseau et le retour au dernier paquet démarré ne sont prouvés que dans [pin_tests.rs](../../../../crates/inser-core/src/harness/package/pin_tests.rs). Aucune deuxième épingle réelle n’est possible : la dernière release orcharness publiée est la 0.6.1, les tags 0.6.2 à 0.6.8 n’ont pas de release. La reprise de sessions Bash et la priorité réelle de `tiers.txt` n’ont jamais été jouées, et un profil vierge hors ligne affiche l’échec curl au lieu de « Aucun harness installé ».

**FR-071** — Une nouvelle version d’inser qui épingle une release orcharness plus récente la vérifie, la pose et la démarre en gardant les sessions des deux familles. Un échec réseau ou un Kernel qui ne démarre pas laisse le dernier paquet sain actif, avec un message distinct.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-71.1 | un profil jetable sur l’épingle 0.6.1 avec des sessions Kernel et Bash ayant des tours, et une build d’inser qui épingle la release orcharness suivante | j’ouvre cette build en ligne puis relance | l’épingle suivante est vérifiée, posée puis prise au démarrage, les sessions des deux types se relisent et acceptent un tour, et un `tiers.txt` valide plus récent reste prioritaire |
| AC-71.2 | un profil vierge ou une épingle suivante à télécharger | le réseau est coupé, puis la source est injoignable | un profil vierge affiche « Aucun harness installé » et non l’échec curl, un profil existant garde son paquet, et le téléchargement n’est pas relancé en boucle |
| AC-71.3 | l’épingle suivante posée dont le Kernel ne démarre pas (programme rendu non exécutable, octets intacts) | inser démarre | le dernier Kernel démarré de la même famille reprend sa place, le retour arrière est signalé une fois et aucune session ne bascule vers Bash ni vers RPC 2 |

**SC-071 · Test mesurable** — Deux passages réels 0.6.1 vers l’épingle suivante sur deux profils jetables : 100 % des sessions Kernel et Bash relues et un tour réussi par type. Un retour arrière réel et une coupure réseau sans paquet perdu. Messages capturés en FR et EN.

**Dépendances** — Ressource du propriétaire : publication d’une release orcharness 0.6.2 ou ultérieure (ni brouillon ni préversion, avec `SHA256SUMS`) et choix de la version à épingler. US49 et US64 ne sont pas requises : deux builds locales d’inser sur le même profil suffisent, la diffusion par le canal relevant de US64. Points à trancher : `KERNEL_BUILD` et `KERNEL_RELEASE_URL` sont partagés par les épingles Mac et Windows, donc changer l’épingle Mac impose une décision sur l’entrée Windows sans rouvrir ce volet suspendu ; GitHub ne répond pas 403 ou 429 à la demande, donc ces cas et `Retry-After` restent prouvés par tests, sauf si le propriétaire accepte un serveur local derrière le vrai curl.

**Preuve de clôture** — Réel : vraie release publiée, versions effectives du Kernel et de Bash relevées avant et après, journal de démarrage du retour arrière, captures FR et EN de Réglages › Application. Le passage simulé 0.6.1 vers 0.6.2 de `pin_tests.rs` et l’installation de 0.6.8 comme paquet tiers ne suffisent pas.

[Découpage](tasks.md#us71) · [Recette](quickstart.md#us71)

<a id="us72"></a>

## US72 · Guider, décider le plan et réduire sur le vrai Kernel en cas d’échec · P1 · a + c

En tant que développeuse qui pilote un tour, je veux que le guidage, la décision de plan et la réduction gardent leurs garanties sur le vrai Kernel quand la cible change ou que la réponse se perd afin de ne jamais perdre une consigne, une note ou une mesure.

**Reprend** — [DEV-INS-25](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-25) · [DEV-INS-26](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-26) · [DEV-INS-27](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-27)

**Pourquoi ce rang** — Les parcours nominaux d’US01, US02 et US03 sont vus à l’écran sur les vrais Kernel 0.6.1 et 0.6.8 avec un moteur local simulé (int05, int16, int17). Le tour remplacé, la réponse perdue, le plan remplacé depuis une autre fenêtre et la coupure ne sont prouvés que sur harness simulé ([steer.rs](../../../../crates/inser-agents/src/store/queue/steer.rs), [plan.rs](../../../../crates/inser-agents/src/store/approvals/plan.rs)). Sur `main`, `save_plan` écrit déjà la note de révision dans le stockage local, mais aucune recette ne l’a relue après un redémarrage. Après `harness_compact`, aucun vrai moteur n’a rendu de mesure : le gain chiffré n’existe que sur double ([compact.rs](../../../../crates/inser-agents/src/store/compact.rs)).

**FR-072** — Sur le vrai Kernel, un guidage, une décision de plan ou une réduction dont la cible a changé, dont la réponse se perd ou dont la connexion tombe ne produit ni second effet ni perte de texte. La note de plan survit à un redémarrage et le gain de réduction s’affiche dès qu’un vrai moteur rend deux mesures comparables.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-72.1 | un tour 7 en cours sur Kernel réel, remplacé par le tour 8 ou suivi d’un gel du harness juste après l’envoi | je guide le tour 7, puis rouvre le fil et clique deux fois | le Kernel refuse la consigne sans interrompre le tour 8, ou la consigne reste « à vérifier » jusqu’à la relecture du journal, et une seule injection au plus est consignée |
| AC-72.2 | un plan A avec une note de révision, ouvert dans deux fenêtres sur Kernel réel | B remplace A dans la seconde fenêtre, ou l’app est relancée après une coupure, puis je valide A | aucun accord n’est reporté sur B, la note est relue intacte après le redémarrage et la décision enregistrée est relue au journal |
| AC-72.3 | un fil au repos avec un brouillon, sur Kernel réel avec un moteur qui émet `tokenUsage` | je confirme la réduction | deux mesures datées encadrent la réduction, le gain n’apparaît que si elles sont comparables et le brouillon reste identique |

**SC-072 · Test mesurable** — Sur Kernel 0.6.1 et 0.6.8, six essais (guidage sur tour remplacé, guidage à réponse perdue, plan remplacé ailleurs, plan après redémarrage, réduction mesurée, réduction sans mesure) : zéro injection en double, zéro départ supplémentaire, zéro accord reporté, note relue à l’octet près et gain chiffré pour le seul essai mesuré.

**Dépendances** — Mesure après réduction : compte Codex ou Claude d’essai (c), ou moteur local simulé qui émet `tokenUsage` après `context_compacted` ; point à trancher par le propriétaire. Moteur non pilotable : sur 0.6.1, `steeringEngines` vaut `codex` et `claude` ([docs/reviews/2026-12-15-comparatif-agents.md](../../../../docs/reviews/2026-12-15-comparatif-agents.md)) ; point à trancher, accepter un moteur réel hors liste s’il existe ou laisser cette branche sur double.

**Preuve de clôture** — GPUI réel en français et en anglais sur Kernel 0.6.1 et 0.6.8, coupures par les actions d’hôte du lanceur E2E (`geler-harness`, `relancer-app`), journaux du daemon joints. La mesure après réduction vient d’un moteur réel ou d’un moteur local annoncé comme tel. Les tests `ac_01_2_*`, `plan_remplace_ailleurs_*` et `sc_003_*` sur double ne suffisent pas.

[Découpage](tasks.md#us72) · [Recette](quickstart.md#us72)

<a id="us73"></a>

## US73 · Variante depuis un message sur un hôte qualifié · P2 · b

En tant que développeur qui veut explorer une autre piste, je veux que « Modifier depuis ici » crée sur mon vrai harness une variante au bon préfixe et aux bons fichiers afin de repartir d’un état exact sans toucher la source.

**Reprend** — [DEV-INS-30](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-30)

**Pourquoi ce rang** — Le panneau de variante, le choix des fichiers, les écarts et le reçu sont prouvés sur le double strict ([double.rs](../../../../crates/inser-agents/src/review/variant/double.rs)), servi seulement sous `INSER_HARNESS=mock` avec `INSER_MOCK_VARIANT=us06` (int62). Sur un vrai hôte, l’action se réduit à récupérer le texte du message ([docs/variante-fil.md](../../../../docs/variante-fil.md)). `harness_fork_task` sert déjà le menu de session ([sessions.rs](../../../../crates/inser-agents/src/store/sessions.rs)), mais `ForkCall` ne porte que `taskId`, `checkpoint` et `forkId` : rien ne garantit le préfixe repris par le moteur, la copie des non suivis choisis ni une relecture après réponse perdue. AMONT-2 vise l’annulation d’un tour et ne couvre pas ce manque.

**FR-073** — Inser n’active la variante sur un hôte que s’il annonce un protocole qui garantit le préfixe exact, l’état de fichiers choisi et une relecture idempotente par identifiant de variante. Le brouillon ouvert adresse la tâche de la copie, jamais une session neuve dans le projet source.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-73.1 | un Kernel candidat qui annonce le protocole et une session de quatre messages | je choisis « Conserver mes fichiers » depuis le deuxième message avec un fichier non suivi coché | la variante ne reprend que le premier échange, contient les fichiers courants et le non suivi, et la source garde son brouillon et ses fichiers |
| AC-73.2 | le même hôte et un dossier modifié depuis le tour 1 | je choisis « Repartir des fichiers de ce point » puis confirme | les écarts affichés correspondent au reçu de l’hôte et le brouillon de la variante part dans la copie isolée |
| AC-73.3 | une réponse perdue après la création, ou les paquets 0.6.1 et 0.6.8 sans annonce | je rouvre la session source | la variante est relue par son identifiant sans seconde copie, ou seule la récupération du texte est proposée sans appel à `harness_fork_task` |

**SC-073 · Test mesurable** — Sur Kernel candidat, quatre messages et deux états de fichiers : chaque choix restitue le texte du deuxième message et les empreintes de préfixe et d’arbre attendues par `verify`, la source garde son empreinte, et un rejeu du même identifiant ne crée aucune seconde tâche.

**Dépendances** — AMONT-10 (nouveau contrat proposé) et Kernel candidat. Le ticket d’origine dépend de DEV-INS-29 (US05, reprise par US58) ; point à trancher : la variante n’appelle pas l’annulation et peut se clore sans US58.

**Preuve de clôture** — GPUI réel en français et en anglais sur un Kernel candidat servant AMONT-10, moteur local déterministe accepté s’il est annoncé. Le double strict et la récupération du texte sur 0.6.1 et 0.6.8 restent des étapes.

[Découpage](tasks.md#us73) · [Recette](quickstart.md#us73)

<a id="us74"></a>

## US74 · Citations exactes sur le vrai Kernel et une forge d’essai · P1 · a + c

En tant que relecteur, je veux que mes citations de fils et de PR restent exactes sur le vrai Kernel et une vraie forge quand les titres se répètent ou que la source change afin que l’agent reçoive le bon extrait.

**Reprend** — [DEV-INS-32](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-32)

**Pourquoi ce rang** — La citation d’un message est vue à l’écran sur harness simulé (int63, int68) et le lecteur de PR par URL sur GitHub réel, public et privé, en FR et en EN (GH3, GH4). Les fils homonymes de deux projets, la citation de trois mots, la source archivée ou devenue privée et la référence ancienne ne sont prouvés que par [reference_tests.rs](../../../../crates/inser-agents/src/compose/drafts/reference_tests.rs), alors que `Staleness` existe dans [references.rs](../../../../crates/inser-agents/src/compose/references.rs). Une lecture de PR vaut 60 s pour l’envoi (`PULL_FRESH` dans [references.rs](../../../../crates/inser-agents-ui/src/thread/references.rs)). La dispense d’accord pour une PR du dépôt du projet (N3) n’a été jouée qu’en français.

**FR-074** — Sur le vrai Kernel et une forge d’essai réelle, chaque pièce citée rouvre sa source exacte, seul le passage choisi part, et une source changée, disparue ou devenue inaccessible est signalée avant tout envoi.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-74.1 | deux fils homonymes dans deux projets sur Kernel réel et une PR d’essai citée par URL | je cite trois mots du second fil et ajoute la PR | chaque carte rouvre la bonne source et l’aperçu d’envoi ne contient que les trois mots et les données de PR approuvées |
| AC-74.2 | un brouillon qui cite une PR dont la tête a avancé et un message dont la session a été supprimée | je rouvre le brouillon puis tente l’envoi | les deux références sont signalées anciennes, je remplace l’une et retire l’autre, et le reste du texte part seul |
| AC-74.3 | un dépôt d’essai devenu privé ou archivé, et une PR du dépôt du projet | je choisis la référence en français puis en anglais | la source inaccessible est bloquée sans lecture étendue et la dispense d’accord s’affiche dans les deux langues |

**SC-074 · Test mesurable** — Sur Kernel réel et forge d’essai, trois pièces de types différents (message entier, extrait, PR) rouvrent leurs sources exactes, deux références périmées sur deux sont détectées avant l’envoi, et un retrait exclut tout le contenu concerné.

**Dépendances** — Compte GitHub et dépôt d’essai que le propriétaire peut faire avancer, passer en privé ou archiver, partagés avec US55 et US56 (c). Point à trancher : une tête changée moins de 60 s après la dernière lecture (`PULL_FRESH`) n’est pas vue à l’envoi ; accepter cette fenêtre ou relire à l’envoi.

**Preuve de clôture** — GPUI réel en français et en anglais sur Kernel 0.6.1 ou 0.6.8 et GitHub d’essai, tête de PR avancée par un vrai `git push`. Les tests de `reference_tests.rs` et les captures sur harness simulé ne suffisent pas.

[Découpage](tasks.md#us74) · [Recette](quickstart.md#us74)

<a id="us75"></a>

## US75 · Lier, suivre et lire une PR sur un vrai dépôt · P1 · c + a

En tant que responsable de PR, je veux que la liaison, la CI et les discussions se comportent sur un vrai dépôt GitHub comme sur la forge simulée afin de me fier à la fiche pour savoir ce qui reste à corriger.

**Reprend** — [DEV-INS-35](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-35) · [DEV-INS-36](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-36) · [DEV-INS-37](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-37)

**Pourquoi ce rang** — La liaison par URL, les statuts de CI et un fil ouvert avec un commentaire général sont vus sur GitHub réel, public et privé, en FR et en EN (passes GH2 et GH3 du 17 décembre). Tout le reste n’existe que sur forge simulée (`INSER_MOCK_FORGE=review`, `INSER_MOCK_DISCUSSIONS=recette`) : suggestion de la PR d’une branche suivie dans [pr_link.rs](../../../../crates/inser-core/src/session_panel/pr_link.rs), contrôle requis en échec, alerte unique, changement de tête et quota dans [pr_ci.rs](../../../../crates/inser-core/src/session_panel/pr_ci.rs), filtres, pagination coupée et fil résolu à distance dans [pr_discussions.rs](../../../../crates/inser-core/src/session_panel/pr_discussions.rs). C’est le dernier écart d’US11, US12 et US13.

**FR-075** — Sur un dépôt d’essai, la fiche suggère la PR de la branche suivie par le dossier. Quand le worktree d’une session est en tête détachée, elle montre la branche d’origine et propose « Lier la PR de cette branche… » : la recherche ne part qu’au clic et rien n’est lié sans choix. Elle isole un contrôle requis en échec avec une seule alerte par transition, et ne déclare une liste de discussions complète qu’après lecture de toutes ses pages. Aucune écriture distante n’est émise.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-75.1 | un dépôt d’essai où le dossier principal suit la PR 4 et une session en worktree, en tête détachée, vient de la branche d’une PR ouverte créée hors d’inser | j’ouvre la fiche, choisis « Lier la PR de cette branche… » puis la PR, sans saisir d’URL, et je délie | aucune recherche ne part avant le clic, la PR choisie est liée, la 4 ne la remplace pas et le retrait ne ferme rien sur github.com |
| AC-75.2 | une règle de protection qui exige un contrôle en échec, un contrôle facultatif réussi et une tête B poussée pendant que les résultats de A arrivent | j’active le suivi, ouvre l’échec puis arrête le suivi | l’échec requis est isolé avec lien et extrait, une seule alerte est créée par transition, les verts de A restent dans l’historique de A et aucune lecture ne part après l’arrêt |
| AC-75.3 | une PR d’essai avec plus de 50 fils dont un ouvert, un résolu, un ancien après un push et un commentaire général | je filtre les demandes actives, puis je rafraîchis après une seconde page coupée pendant que le fil ouvert est résolu sur github.com | le compteur actif est juste, le caractère incomplet disparaît seulement après lecture complète et la demande quitte la liste active sans effacer mon brouillon |

**SC-075 · Test mesurable** — Sur un dépôt d’essai public : la PR de la branche d’origine proposée au clic sur deux worktrees, zéro liaison sans choix, zéro faux vert sur deux têtes, une seule alerte pour trois livraisons du même échec, zéro lecture pendant cinq périodes de `POLL_MS` après l’arrêt, compteur actif égal aux fils ouverts sur deux pages. Zéro écriture dans le journal du relais `gh`.

**Dépendances** — Compte GitHub d’essai et dépôt d’essai public avec règle de protection et workflow qui échoue sur demande : un dépôt privé du plan gratuit rend les règles illisibles (403). PR créées hors d’inser, par `gh`, pour ne pas recouvrir US56 ; la suggestion par lien publié se rejoue après US56. Point à trancher : un quota épuisé ne se provoque pas sans abuser de l’API, la recette le jouerait par le relais `gh` qui renvoie le 403 et les en-têtes `x-ratelimit-*` relevés sur GitHub réel. Forks homonymes et relance hors ligne restent sur double, sauf si le second compte d’US76 sert à créer un fork.

**Preuve de clôture** — Réel GitHub : dépôt d’essai, PR et fils relus par `gh pr view` et `gh api`, journal du relais `gh` sans écriture, captures FR et EN de la fiche. La forge simulée et les passes GH2 et GH3 ne suffisent pas pour les cas listés.

[Découpage](tasks.md#us75) · [Recette](quickstart.md#us75)

<a id="us76"></a>

## US76 · Trois verdicts de revue avec un second compte · P1 · c

En tant que relectrice, je veux approuver ou demander des changements sur la PR d’un autre compte depuis inser afin que mon verdict public soit exactement celui de l’aperçu confirmé.

**Reprend** — [DEV-INS-40](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-40)

**Pourquoi ce rang** — La revue « Commenter », le refus d’approbation par l’auteur et un fil résolu puis rouvert sont joués sur de vrais dépôts en FR et EN (GH2, GH3). GitHub interdit à l’auteur d’approuver sa propre PR ou d’y demander des changements : avec un seul compte, ces deux verdicts, les droits manquants, la ligne obsolète et l’accusé perdu ne sont prouvés que sur double (`INSER_MOCK_PUBLIC_REVIEW`, [pr_review.rs](../../../../crates/inser-core/src/session_panel/pr_review.rs)). Les captures prévues pour un fil résolu entre l’affichage et le clic n’ont pas été rejouées. Voir [docs/revue-publique.md](../../../../docs/revue-publique.md).

**FR-076** — Avec un second compte d’essai, chaque verdict publié porte seulement les notes de l’aperçu confirmé sous le compte affiché. Une action interdite, périmée ou dont l’accusé s’est perdu ne part jamais deux fois et montre son motif.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-76.1 | un second compte collaborateur, une PR d’essai du premier compte, deux notes pour GitHub et un brouillon privé | je publie « Demander des changements » puis, sur une nouvelle tête, « Approuver » après aperçu | chaque revue relue sur github.com porte son verdict, les seules notes de l’aperçu et le compte affiché, et le brouillon privé est intact |
| AC-76.2 | un compte sans droit d’écriture sur le dépôt public, ou une note dont la ligne est devenue obsolète après un push | je choisis la résolution d’un fil ou la publication de la note | l’action est bloquée avec son motif, le commentaire reste éditable et rien ne part |
| AC-76.3 | l’accusé de publication perdu par le relais `gh`, ou le fil résolu par l’autre compte entre l’affichage et le clic | je reviens sur la PR ou confirme l’action | le serveur est relu et la revue apparaît une seule fois, ou rien ne part et « Rien n’est parti » s’affiche avec le motif |

**SC-076 · Test mesurable** — Trois verdicts publiés sur une PR d’essai : contenus distants identiques aux trois aperçus confirmés, zéro doublon après un accusé perdu, zéro fil modifié hors de la cible. FR et EN.

**Dépendances** — Second compte GitHub d’essai, collaborateur en écriture sur le dépôt d’essai, et un état sans droit (compte non collaborateur sur le dépôt public). Accord explicite du propriétaire pour chaque publication. Point à trancher : l’accusé perdu se provoque par un relais `gh` qui exécute la vraie requête puis tait la réponse, comme le relais filtrant des passes GH2 et GH3 ; le propriétaire confirme que cela compte comme réel. Hors US56 et US66 : la PR d’essai est créée par `gh`.

**Preuve de clôture** — Réel GitHub : revues et fils relus par `gh api` avant et après, journal du relais, captures FR et EN de l’aperçu et de la confirmation. Les 246 tests sur double ne suffisent pas.

[Découpage](tasks.md#us76) · [Recette](quickstart.md#us76)

<a id="us77"></a>

## US77 · Lire une pile de trois PR sur GitHub · P2 · c + a

En tant que mainteneuse d’une évolution en plusieurs étapes, je veux voir une vraie pile de trois PR bloquée, revalidée puis réordonnée sur GitHub afin de ne jamais fusionner une couche sur la mauvaise base.

**Reprend** — [DEV-INS-42](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-42)

**Pourquoi ce rang** — La vue de pile lit une pile de deux PR sur GitHub réel (GH2, GH3). Pile de trois couches, cycles et changement de base ne sont prouvés que sur double (`INSER_MOCK_STACK=trois`). Le transport `GhStackForge` refuse volontairement toute écriture, car GitHub ne conditionne ni le changement de base ni la création par la tête (`production_refusal` dans [pr_stack.rs](../../../../crates/inser-core/src/session_panel/pr_stack.rs), [docs/piles-pr.md](../../../../docs/piles-pr.md)). Cette US prouve ce refus et la relecture après une opération faite sur GitHub, sans ouvrir d’écriture.

**FR-077** — Sur un dépôt d’essai, la pile de trois PR montre la chaîne et le blocage par couche, la confirmation d’un changement de base ou d’une PR enfant affiche « fais-le sur GitHub » sans aucune écriture, et la pile relue après l’opération faite sur GitHub revalide la couche.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-77.1 | trois PR A, B et C empilées sur le dépôt d’essai, A en échec | j’ouvre la pile depuis la fiche de C | la chaîne et le blocage de A sont visibles et aucune couche dépendante n’est proposée à la fusion |
| AC-77.2 | A fusionnée en squash sur github.com hors d’inser et B qui cible encore la branche de A | je prépare la mise à jour de base de B, confirme, change la base sur github.com puis relis la pile | l’aperçu montre l’impact, la confirmation refuse sans écriture, puis B est revalidée sur la nouvelle base et C reste bloquée par B |
| AC-77.3 | deux PR dont les bases forment une boucle ou une base modifiée sur github.com pendant mon absence | je reviens à la pile | les relations incertaines sont isolées, les reçus restent visibles et toute opération attend la correction du lien |

**SC-077 · Test mesurable** — Pile réelle de trois PR, la première bloquée : zéro fusion aval, zéro écriture dans le journal du relais `gh`, B revalidée sur sa nouvelle base après l’opération faite sur GitHub, C indépendante de cet accord.

**Dépendances** — Compte et dépôt GitHub d’essai, accord du propriétaire pour créer, fusionner et recibler les PR d’essai par `gh` ou sur github.com. La fusion de A se fait hors d’inser pour ne pas recouvrir US66. Point à trancher : garder le refus d’écriture comme comportement final ; ouvrir l’écriture exigerait une garantie de la forge et sort du lot. À vérifier pendant la recette : GitHub accepte-t-il deux PR dont les bases forment une boucle ; sinon le cycle reste prouvé sur double.

**Preuve de clôture** — Réel GitHub : pile relue par `gh pr list` avant et après chaque étape, journal du relais sans écriture, captures FR et EN de la pile, de l’aperçu et du refus. Le double de pile ne suffit pas.

[Découpage](tasks.md#us77) · [Recette](quickstart.md#us77)

<a id="us78"></a>

## US78 · Ports de deux worktrees joués dans l’app · P1 · a

En tant que développeuse qui lance deux versions du même projet, je veux ouvrir depuis la fiche de chaque session le serveur de son worktree afin de tester la bonne version sans ouverture croisée.

**Reprend** — [DEV-INS-46](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-46)

**Pourquoi ce rang** — La détection macOS par libproc est prouvée par des tests sur de vrais serveurs locaux en IPv4 et IPv6 et par huit vues FR et EN sur double ([servers.rs](../../../../crates/inser-core/src/session_panel/servers.rs)). La fiche n’a jamais été jouée dans l’app sur deux vrais worktrees avec leurs serveurs, les liens n’ont pas été ouverts dans un navigateur, et la relecture à la fermeture d’un terminal n’a pas de test. Le volet Windows est suspendu et hors de cette US.

**FR-078** — Dans l’app, sur deux worktrees réels, chaque fiche liste le serveur lancé depuis son propre terminal et l’ouvre dans le navigateur par défaut après revérification. Un serveur arrêté ou un port repris par un autre processus n’est jamais présenté comme actif.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-78.1 | deux worktrees d’un projet témoin, chacun avec un serveur lancé depuis son terminal inser sur un port différent | j’ouvre chaque fiche, clique chaque lien puis arrête A | chaque lien ouvre le bon serveur dans le navigateur, celui de A disparaît et B reste joignable |
| AC-78.2 | le port de A repris par un processus hors des dossiers de session après l’arrêt de A | je clique l’ancien lien de A ou saisis son adresse à la main | rien n’est attribué à A, l’adresse reste marquée « manuelle » et aucune commande d’arrêt n’est proposée pour ce processus |
| AC-78.3 | le terminal qui portait le serveur de A fermé pendant que la fiche est affichée | je reviens sur la fiche | le relevé est relu, daté et invalidé, et l’actualisation ou la saisie manuelle reste disponible |

**SC-078 · Test mesurable** — Deux worktrees réels puis une réutilisation de port : zéro ouverture croisée sur quatre clics, zéro serveur tiers arrêtable, B joignable après chaque arrêt de A.

**Dépendances** — Aucune externe. Processus locaux et navigateur par défaut sur Mac. La mise en place peut reprendre le projet témoin d’US53 sans en dépendre.

**Preuve de clôture** — GPUI réel FR et EN sur Kernel réel avec deux worktrees, deux serveurs témoins et un processus tiers, sortie `lsof -nP -iTCP -sTCP:LISTEN` avant et après, onglets du navigateur capturés. Les tests unitaires et les vues sur double ne suffisent pas.

[Découpage](tasks.md#us78) · [Recette](quickstart.md#us78)

<a id="us79"></a>

## US79 · Moteur d’aperçu fourni et preuve web rejouée · P2 · à trancher + c

En tant que développeuse web, je veux un aperçu de session qui marche sans option de lancement et des preuves web sans donnée de champ visible afin de vérifier ma page et joindre une preuve sûre dès l’installation.

**Reprend** — [DEV-INS-47](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-47) · [DEV-INS-48](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-48)

**Pourquoi ce rang** — L’aperçu et la preuve web sont prouvés en réel avec un moteur fourni par `--preview-engine` ([preview.rs](../../../../crates/inser-app/src/preview.rs), [docs/onglet-apercu.md](../../../../docs/onglet-apercu.md)) sur des pages synthétiques. Sans cette option, seule l’ouverture externe reste. Le repli externe, la perte du serveur avec image figée et l’enregistrement APNG ne sont pas joués en réel. Une valeur de champ reste visible dans les pixels capturés et une ligne console est mal alignée sous « Erreurs à joindre » ([proof.rs](../../../../crates/inser-agents-ui/src/review/preview/proof.rs)).

**FR-079** — La provenance du moteur d’aperçu est décidée par le propriétaire et documentée. Avec ce moteur, le repli externe, l’image figée, l’enregistrement et le masquage des champs se vérifient en réel, et aucune valeur de champ ne part sans masquage visible à la relecture.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-79.1 | l’app lancée sans moteur disponible, puis une navigation hors de l’origine avec le moteur retenu | j’ouvre l’aperçu d’un serveur vérifié et je choisis l’ouverture externe | le motif est affiché, l’URL s’ouvre dans le navigateur par défaut après mon clic et aucune donnée de navigation personnelle n’entre dans l’onglet |
| AC-79.2 | un aperçu réel ouvert et le serveur témoin arrêté pendant la consultation | je relance le serveur puis reprends l’onglet | l’ancienne image est signalée comme figée, le fil et le terminal restent utilisables et seul cet onglet reprend |
| AC-79.3 | une page avec un champ rempli et un enregistrement lancé jusqu’à sa limite | je relis la preuve avant de la joindre | le clip APNG finalisé est prévisualisable, la valeur du champ est masquée ou signalée avant l’ajout et chaque pièce se retire seule |

**SC-079 · Test mesurable** — Avec le moteur retenu, en FR et EN : un repli externe, une image figée puis reprise, un clip APNG joint puis retiré, zéro valeur de champ lisible dans les PNG et APNG joints, alignement de « Erreurs à joindre » corrigé.

**Dépendances** — Décision du propriétaire : embarquer un moteur dans le bundle (taille, licence, mises à jour, signature avec US49) ou garder un moteur installé séparément avec une procédure documentée. Second point à trancher : masquage automatique des champs, qui exigerait que le moteur annonce leurs rectangles, ou avertissement à la relecture avec masquage manuel. Moteur fourni sur le Mac de recette.

**Preuve de clôture** — Réel : vrai moteur selon la décision, serveur témoin local, captures FR et EN, PNG et APNG joints relus image par image. Le double `FakeEngine` et l’essai int47 avec `--preview-engine` ne suffisent pas pour les cas listés.

[Découpage](tasks.md#us79) · [Recette](quickstart.md#us79)

<a id="us80"></a>

## US80 · Sélecteur de fenêtres macOS et permission réels · P1 · c

En tant que développeuse desktop, je veux choisir une fenêtre dans le vrai sélecteur de macOS afin de joindre cette seule fenêtre masquée, sans jamais exposer mon bureau.

**Reprend** — [DEV-INS-49](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-49)

**Pourquoi ce rang** — Le compositeur, le recadrage et le masquage dans le PNG final sont joués dans l’app réelle en FR et EN, mais avec `SyntheticPicker` (`INSER_MOCK_WINDOW_PICKER`, [window_capture.rs](../../../../crates/inser-app/src/window_capture.rs)). Le pont `ScreenCaptureKitPicker.swift` est compilé et testé par appels simulés dans [native.rs](../../../../crates/inser-core/src/backend/window_capture/native.rs). Le sélecteur `SCContentSharingPicker` et la permission réelle n’ont jamais été exercés. Le sélecteur natif est aussi désactivé dès que `MCP_APP_DESKTOP_BRIDGE_PORT` est défini, donc la recette pilotée par mcp-app-desktop ne peut pas l’atteindre.

**FR-080** — Sur un Mac de recette autorisé, le sélecteur du système désigne la seule fenêtre jointe. Refus, annulation ou fenêtre disparue ne produisent aucune capture de secours et laissent l’ajout manuel d’image disponible.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-80.1 | deux fenêtres témoins de même titre sur deux écrans et la permission accordée | je choisis la seconde dans le sélecteur de macOS et masque une zone | l’aperçu et le PNG final montrent uniquement cette fenêtre recadrée, le masque remplace les pixels |
| AC-80.2 | la permission retirée dans Réglages Système, ou la fenêtre choisie fermée avant la capture | je confirme la prise | aucune autre fenêtre ni bureau ne la remplace, le motif est affiché et l’ajout manuel d’image reste possible |
| AC-80.3 | le sélecteur de macOS annulé, ou l’aperçu fermé après un changement de session | je reviens aux brouillons | aucune image n’est jointe, la destination est à reconfirmer et aucun temporaire n’est laissé |

**SC-080 · Test mesurable** — Sur deux fenêtres homonymes réelles : une seule image du bon contenu jointe. Refus, fenêtre fermée et annulation : zéro pièce et zéro capture de secours. FR et EN.

**Dépendances** — Mac de recette sous macOS 14 ou plus, deux écrans, deux fenêtres témoins homonymes, accord du propriétaire pour accorder puis retirer la permission. Les gestes dans le sélecteur se jouent à la main ou par un pilote qui ne définit pas `MCP_APP_DESKTOP_BRIDGE_PORT`. Point à trancher : savoir si `SCContentSharingPicker` exige la permission d’enregistrement de l’écran, et si une build non signée garde cette permission d’une version à l’autre (lien avec US49).

**Preuve de clôture** — Réel : sélecteur et permission de macOS, captures FR et EN du sélecteur, de l’aperçu et du refus, PNG final relu, état de la permission noté avant et après. `SyntheticPicker` et les tests du pont ne suffisent pas.

[Découpage](tasks.md#us80) · [Recette](quickstart.md#us80)

<a id="us81"></a>

## US81 · Arrêt ciblé et départs du plan sûrs en cas d’échec réel · P1 · a

En tant que développeuse qui suit plusieurs délégations, je veux que l’arrêt d’un sous-agent et la commande du plan restent sûrs sur le vrai Kernel quand la vue est ancienne, que le moteur refuse ou que la connexion tombe afin de ne jamais arrêter autre chose que la cible.

**Reprend** — [DEV-INS-51](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-51) · [DEV-INS-52](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-52)

**Pourquoi ce rang** — L’arrêt d’un seul enfant (int18) et la pause puis la reprise des départs (int26) sont prouvés sur vrai Kernel avec moteur simulé, en FR et en EN. La vue ancienne, le refus et la coupure de `harness_interrupt_agent` ne sont prouvés que sur transport double ([agent_stop.rs](../../../../crates/inser-agents/src/store/tests/missions/agent_stop.rs)). La coupure après l’arrêt global et la reconnexion sans `harness_plan_control` ne le sont que par les tests `mission_rpc4_us28_*` de [departures_tests.rs](../../../../crates/inser-agents/src/review/missions/departures_tests.rs). La pause vue depuis une autre fenêtre n’est prouvée que par un test GPUI.

**FR-081** — Sur le vrai Kernel, un arrêt d’enfant confirmé depuis une vue ancienne, refusé ou coupé n’atteint aucun autre agent et ne se replie jamais sur l’arrêt du parent. Après une coupure, la commande du plan relit séparément départs et travailleurs, ne rejoue rien et explique les actions absentes.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-81.1 | un enfant A terminé ou un tour 5 qui réutilise son nom, sur Kernel réel | je confirme l’arrêt depuis la vue du tour 4 | le Kernel répond `not_running`, la liste est relue et ni un autre enfant ni le parent n’est interrompu |
| AC-81.2 | un arrêt d’enfant en vol, puis le Kernel gelé et tué | je relance le Kernel et reviens sur l’onglet Agents | l’effet reste inconnu jusqu’à la relecture du journal du parent, rien n’est rejoué et le journal compte zéro arrêt global |
| AC-81.3 | un plan de trois étapes en pause dans deux fenêtres, puis l’arrêt global confirmé et la connexion coupée | je me reconnecte sur un profil qui n’annonce pas `harness_plan_control` | la pause était visible dans la seconde fenêtre, départs et travailleurs sont relus séparément, aucune commande ancienne ne part et les actions absentes sont expliquées |

**SC-081 · Test mesurable** — Sur Kernel réel, deux enfants et un travailleur : exactement un arrêt par confirmation valide, zéro arrêt global pour une vue ancienne, un refus ou une coupure. Après reconnexion, zéro commande de plan rejouée dans le journal du daemon.

**Dépendances** — Aucune externe. Points à trancher : un refus `unsupported` réel demande un moteur que le Kernel n’annonce pas pour `agentInterruptProtocol`, et l’hôte en lecture seule doit être un profil réel sans `planControlProtocol` ; si aucun paquet 0.6.1 ou 0.6.8 ne s’y prête, le propriétaire décide si ces branches restent sur double. La note d’int26 « la pause porte sur la session » est à confirmer.

**Preuve de clôture** — GPUI réel en français et en anglais sur Kernel 0.6.1 et 0.6.8 avec moteur local simulé, coupures par `geler-harness` et `tuer-harness`, journal SQLite du daemon joint. Les tests sur transport double et `DepartureDouble` ne suffisent pas.

[Découpage](tasks.md#us81) · [Recette](quickstart.md#us81)

<a id="us82"></a>

## US82 · Objectif et preuves d’essai liés à une révision réelle · P1 · b + a

En tant que responsable d’un essai, je veux qu’un contrôle relevé par l’hôte prouve la version testée afin qu’un objectif atteint et une colonne de comparaison passent au vert sur le vrai Kernel.

**Reprend** — [DEV-INS-53](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-53) · [DEV-INS-55](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-55)

**Pourquoi ce rang** — L’objectif borné et le tableau des preuves sont livrés et prouvés en FR et EN sur harness simulé (US29, US31). `goal.checked` rend un arbre Git (`tree`) alors que `harness_changes` et les checkpoints portent un commit : [versions.rs](../../../../crates/inser-agents/src/thread/changes/versions.rs) refuse toute jointure, et `AgentsStore::record_goal_check` ([goals.rs](../../../../crates/inser-agents/src/store/goals.rs)) n’est appelé par aucune source réelle. En réel, un objectif atteint reste donc « À vérifier » et les tests de la comparaison viennent de la fixture. `goal_tracks` vit en mémoire et aucun tarif par tâche n’est servi.

**FR-082** — Inser rattache un contrôle de l’hôte à la version du diff seulement si l’hôte annonce ce lien ; il marque alors l’objectif vérifié et la colonne comparable. Sans annonce, le comportement actuel reste inchangé, et l’accord d’objectif et les contrôles relevés survivent à un redémarrage d’inser.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-82.1 | un Kernel candidat qui annonce le lien entre contrôle et révision, `runtime.goal` activé et un objectif à deux continuations | le premier contrôle échoue puis le second passe sur le checkpoint courant | l’objectif passe « Atteint » avec la preuve de ce checkpoint et aucune troisième continuation ne part |
| AC-82.2 | trois essais comparés sur ce Kernel, dont un relancé après échec | j’ouvre les preuves puis fais avancer la copie de A | chaque test vient de l’hôte avec sa révision, celui de A devient « Ancien » et aucune preuve de fixture n’apparaît |
| AC-82.3 | un Kernel 0.6.1 ou 0.6.8, un objectif défini puis inser relancé | je rouvre le fil et les preuves | l’accord et les contrôles relevés sont relus, l’objectif reste « À vérifier » avec sa raison et le coût reste « Tarif inconnu » |

**SC-082 · Test mesurable** — Sur Kernel candidat, un objectif atteint et trois colonnes : 100 % des contrôles affichés portent la révision rendue par l’hôte, zéro preuve simulée, zéro continuation au-delà de deux. Sur 0.6.1 et 0.6.8, zéro objectif marqué atteint.

**Dépendances** — AMONT-11 (contrat proposé). Kernel candidat pour Mac. Activation de `runtime.goal` par le propriétaire sur un profil jetable : les relevés de capacités de 0.6.1 et 0.6.8 citent le drapeau mais n’annoncent pas `goalProtocol`, et l’état du drapeau n’y est pas noté. Compte moteur d’essai pour de vrais tours. Point à trancher : accepter « Tarif inconnu » comme état réel du coût (AC-29.2 et AC-31.2 le permettent) ou demander un coût par tâche, hors AMONT-11.

**Preuve de clôture** — Kernel candidat réel, moteur réel sur compte d’essai, journal `goal.checked` relu, captures FR et EN de la carte d’objectif et du tableau des preuves. Le harness simulé et la fixture `INSER_COMPARISON_DOUBLE=fixture` ne comptent pas.

[Découpage](tasks.md#us82) · [Recette](quickstart.md#us82)

<a id="us83"></a>

## US83 · Comparer trois moteurs et reprendre un essai sur le vrai Kernel · P1 · a

En tant que développeuse hésitant entre trois modèles, je veux lancer trois essais puis reprendre un seul échec sur mon vrai Kernel afin d’obtenir des solutions comparables sans relancer celles qui ont réussi.

**Reprend** — [DEV-INS-54](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-54)

**Pourquoi ce rang** — Deux essais sur de vraies copies du même SHA sont prouvés sur Kernel 0.6.1 et 0.6.8 avec deux fournisseurs simulés, en FR et en EN (int36), ainsi que la réouverture du même groupe après arrêt et relance. Trois couples et l’échec suivi de « Relancer cet essai » ne sont prouvés que sur le double du Kernel et la simulation D35 ([docs/comparer-des-moteurs.md](../../../../docs/comparer-des-moteurs.md)). Le groupe, sa base figée et la reprise sont gérés dans [comparison.rs](../../../../crates/inser-agents/src/store/sessions/comparison.rs).

**FR-083** — Sur le vrai Kernel, un lancement à trois couples crée trois copies distinctes à base identique, et la reprise d’un essai en échec réutilise la base figée sans redémarrer les deux autres.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-83.1 | trois couples moteur et modèle éligibles sur Kernel réel et une base propre | je confirme « Lancer les essais » | trois tâches distinctes portent la même consigne et la même révision, et chacune n’écrit que dans sa copie |
| AC-83.2 | un des trois départs en échec et un double clic sur la confirmation | je rouvre le groupe puis choisis « Relancer cet essai » | les deux succès ne repartent pas, le nouvel essai réutilise la base figée dans une nouvelle copie et garde le lien vers la tentative précédente |
| AC-83.3 | le harness gelé juste après l’admission du deuxième essai | je relance l’app et choisis « Vérifier à nouveau » | la tentative incertaine est rapprochée du journal de l’hôte et aucun essai déjà démarré n’est relancé |

**SC-083 · Test mesurable** — Sur Kernel 0.6.1 et 0.6.8 : trois copies à base identique, une reprise ciblée, zéro redémarrage des deux succès dans le journal du daemon et zéro copie supprimée automatiquement.

**Dépendances** — Aucune externe. Points à trancher : D35 obtient trois couples avec deux modèles Codex et Claude Code, à vérifier avec les moteurs simulés sous vrai Kernel ; la cause d’un échec réel de départ (copie refusée, moteur arrêté) reste à choisir. En option, comptes Codex et Claude d’essai (c) pour la ligne « fournisseur réel ».

**Preuve de clôture** — GPUI réel en français et en anglais sur Kernel 0.6.1 et 0.6.8, vraies copies Git et journaux du daemon joints, moteurs locaux simulés acceptés s’ils sont annoncés. Le double du Kernel et D35 restent des étapes. Sans compte fournisseur, la ligne « fournisseur réel » reste « non vérifié ».

[Découpage](tasks.md#us83) · [Recette](quickstart.md#us83)

<a id="us84"></a>

## US84 · Appliquer un essai retenu sur le vrai Kernel · P1 · b + a

En tant que mainteneuse, je veux appliquer au projet l’essai retenu sur mon vrai harness afin d’intégrer le bon résultat sans repasser par la ligne de commande.

**Reprend** — [DEV-INS-56](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-56)

**Pourquoi ce rang** — Favori, revue figée, application avec reçu et réconciliation sont prouvés en FR et EN dans l’app réelle, mais seulement sur `DoubleApply` (US32). Sur 0.6.1 et 0.6.8, `harness_apply_changes` ne prend que `{taskId}` et refuse une session `inPlace` : `KernelApply` ([apply_host.rs](../../../../crates/inser-agents/src/review/actions/apply_host.rs)) rend `Absent` et « Appliquer localement » reste désactivé ([docs/application-comparaison.md](../../../../docs/application-comparaison.md)). Deux fenêtres et accusé coupé n’ont jamais été pilotés à l’écran, faute d’injection de panne dans la fixture.

**FR-084** — Inser n’active « Appliquer localement » que si l’hôte annonce une application conditionnelle, idempotente par `applyId`, avec des refus distincts et une lecture du reçu. Sans annonce, le blocage actuel, avec sa raison et l’accès au diff, reste inchangé.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-84.1 | un Kernel candidat qui annonce l’application conditionnelle et trois essais terminés | je retiens B, relis son diff et confirme l’application locale | seuls les fichiers de B changent dans le projet, A et C restent consultables, le reçu est relu et aucun commit ni push ne part |
| AC-84.2 | le projet cible modifié depuis une seconde fenêtre après la revue | je confirme l’ancien aperçu | l’hôte refuse avec `target_changed`, les écarts s’affichent et une nouvelle revue est exigée |
| AC-84.3 | la réponse d’application perdue après l’effet | je rouvre le groupe | le reçu relu par `applyId` dit « appliquée », aucune seconde application ne part et aucune variante n’est nettoyée |

**SC-084 · Test mesurable** — Sur Kernel candidat, après sélection de B parmi trois essais, `git diff` du projet égale le diff de B. Une confirmation dupliquée et une réponse perdue donnent zéro seconde écriture. Sur 0.6.1 et 0.6.8, zéro appel `harness_apply_changes` depuis la comparaison.

**Dépendances** — AMONT-12 (contrat proposé). Kernel candidat pour Mac. Point à trancher : le moyen de couper la réponse après l’effet sur un hôte réel, par la voie `automation` d’inser ou par le Kernel candidat.

**Preuve de clôture** — Kernel candidat réel, `git status` et `git diff` du projet avant et après, reçu relu par `applyId`, captures FR et EN dont la scène à deux fenêtres. `DoubleApply` et la fixture `INSER_COMPARISON_DOUBLE=fixture` ne comptent pas.

[Découpage](tasks.md#us84) · [Recette](quickstart.md#us84)

<a id="us85"></a>

## US85 · Assembler des contributions sur un hôte réel · P2 · b + a

En tant que responsable de mission, je veux que l’assemblage vérifié tourne sur mon vrai harness afin de démarrer un dépendant sur un code contrôlé sans réunir les contributions à la main.

**Reprend** — [DEV-INS-57](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-57)

**Pourquoi ce rang** — Proposition versionnée, copie de revue, contrôles et départ du dépendant sont prouvés en FR et EN sur le double strict `INSER_MOCK_ASSEMBLY=us33` (US33). Le contrat `AssemblyHost` ([assembly.rs](../../../../crates/inser-agents/src/harness/contract/assembly.rs)) n’est servi par aucun hôte : sur Kernel, Bash et tout hôte réel, seul le mode manuel existe et T165 n’est pas faite ([docs/assemblage-mission.md](../../../../docs/assemblage-mission.md)). Le contrat est synchrone et le double ne lance aucune vraie commande de contrôle. La décision sur le retour de l’assemblage appartient déjà à US63 (AMONT-8) : cette US ne la double pas et ne réalise le contrat US33 que si elle est positive.

**FR-085** — Inser n’active l’assemblage vérifié que si l’hôte annonce `assemblyProtocol` ; la copie, les contrôles et le départ du dépendant passent alors par l’hôte, avec E/S asynchrones dans `inser-core`. Sans annonce, le mode manuel reste seul proposé.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-85.1 | un Kernel candidat qui annonce `assemblyProtocol`, une mission où A et B ont réussi et C dépend d’eux | je valide la proposition puis lance l’assemblage et ses contrôles | l’hôte crée une copie isolée, un vrai contrôle y passe, C démarre sur cette copie et les sources de A, B et du projet sont inchangées |
| AC-85.2 | la connexion coupée juste après la création de la copie | je reviens sur la mission | la copie est retrouvée par lecture, aucun second assemblage ne part et seul « Relire la copie » est proposé |
| AC-85.3 | B qui dépasse une borne après la vérification, sur ce même hôte | je relis la mission | C reste bloqué avec le blocage de B et la proposition précédente reste lisible |

**SC-085 · Test mesurable** — Sur Kernel candidat, une mission à deux producteurs et un dépendant donne une copie, un contrôle réel, un départ de C et zéro écriture dans le projet. Une coupure après création donne zéro seconde copie. Sur 0.6.1 et 0.6.8, zéro appel d’assemblage.

**Dépendances** — Décision de US63 (AMONT-8) : l’assemblage revient ou est abandonné. En cas d’abandon, US85 se clôt en retirant l’assemblage du double et en gardant le mode manuel, sans AMONT-13. Sinon AMONT-13 (contrat proposé), Kernel candidat et option `missions` activée par le propriétaire sur un profil jetable, comme pour US63.

**Preuve de clôture** — Kernel candidat réel, `git worktree list` et `git status` des sources et de la copie avant et après, résultat du contrôle relu chez l’hôte, captures FR et EN. Le double `INSER_MOCK_ASSEMBLY=us33` ne compte pas.

[Découpage](tasks.md#us85) · [Recette](quickstart.md#us85)

<a id="us86"></a>

## US86 · Outils MCP réellement disponibles dans une session · P2 · b + a

En tant qu’utilisatrice d’un projet, je veux voir les outils qu’un connecteur offre vraiment dans ma session afin de savoir ce que l’agent peut appeler sans deviner.

**Reprend** — [DEV-INS-61](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-61)

**Pourquoi ce rang** — Catalogue, cinq états par session et connexion ciblée sont livrés, et l’isolation entre deux sessions est prouvée sur Kernel 0.6.1 et 0.6.8 avec un serveur stdio local (US37). Aucune méthode des deux paquets ne liste les outils d’une tâche : `McpPresence::tools` ([presence.rs](../../../../crates/inser-agents/src/settings/mcp/presence.rs)) rend toujours `ToolsKnowledge::Unknown`. Conflits de définition et panne du serveur ne sont prouvés que sur doubles, et l’état MCP n’est visible que dans les réglages.

**FR-086** — Inser affiche les outils d’un serveur dans une session seulement si l’hôte les rend pour cette tâche, datés et liés à sa connexion ; sans annonce, « inconnus » reste affiché. Conflit de définition et panne du serveur sont prouvés sur Kernel réel.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-86.1 | un Kernel candidat qui annonce la découverte par tâche et un serveur stdio local connecté dans la session A | j’ouvre l’état MCP de A puis de B | A liste les outils annoncés par le serveur avec leur date, B n’en hérite pas |
| AC-86.2 | le Kernel 0.6.8 et un serveur déjà présent dont la définition a changé dans `mcp.json` | je tente de l’activer depuis le catalogue | l’origine et le conflit s’affichent et le fichier garde son empreinte |
| AC-86.3 | le serveur stdio local arrêté pendant une session ouverte sur 0.6.8 | je déconnecte puis rouvre le fil | la dernière observation est datée et marquée périmée, l’état de cette session est relu et l’autre projet reste intact |

**SC-086 · Test mesurable** — Sur Kernel candidat, deux sessions et un serveur à trois outils : trois outils dans A, zéro dans B. Sur 0.6.1 et 0.6.8, zéro outil inventé et zéro écriture de `mcp.json` sur conflit.

**Dépendances** — AMONT-14 (contrat proposé), pour AC-86.1 seulement. AC-86.2 et AC-86.3 relèvent d’inser seul sur 0.6.8. `harness_mcp_gateway`, annoncé par 0.6.8 seulement, sert le relais MCP de Bash ([mod.rs](../../../../crates/inser-core/src/harness/mod.rs)) : vérifier avant de rédiger AMONT-14 qu’il ne rend pas déjà les outils d’une tâche. Point à trancher : montrer l’état MCP dans le fil ou garder les réglages comme seule vue.

**Preuve de clôture** — Kernel candidat réel et serveur stdio local réel pour AC-86.1, Kernel 0.6.8 réel pour les deux autres, empreinte de `mcp.json` avant et après, captures FR et EN. `PresenceFixture` et `INSER_MOCK_MCP=presence` ne comptent pas.

[Découpage](tasks.md#us86) · [Recette](quickstart.md#us86)

<a id="us87"></a>

## US87 · Autoriser un vrai connecteur et insérer son prompt · P1 · a + c

En tant que développeur, je veux autoriser un vrai serveur MCP dans mon navigateur et insérer un de ses prompts afin d’utiliser ce parcours ailleurs que sur un double.

**Reprend** — [DEV-INS-62](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-62)

**Pourquoi ce rang** — Autorisation, liste et formulaire des prompts, aperçu et insertion sans envoi sont livrés et testés sur `AuthFixture` (US38, [docs/connexion-mcp.md](../../../../docs/connexion-mcp.md)). La recette GPUI FR et EN s’arrête à « prompts-lus » : formulaire, aperçu et insertion n’ont pas été joués à l’écran. Les Kernel 0.6.1 et 0.6.8 annoncent tous deux `harness_mcp_login`, `harness_mcp_login_status`, `harness_mcp_login_cancel`, `harness_mcp_logout`, `harness_mcp_prompts` et `harness_mcp_prompt`, mais aucun vrai serveur, navigateur ni Kernel n’a été exercé. Annulation, expiration et révocation n’existent qu’en tests.

**FR-087** — Sur Kernel 0.6.8 réel, un serveur MCP qui exige une autorisation est connecté par le navigateur du Mac, puis son prompt est rempli, prévisualisé et inséré sans envoi. Annulation et révocation sont jouées à l’écran, sans secret dans les journaux.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-87.1 | le Kernel 0.6.8 réel et un serveur MCP qui exige une autorisation et offre un prompt à deux arguments | j’autorise dans le navigateur, remplis le seul argument obligatoire, prévisualise puis insère | le statut « connecté » est relu chez l’hôte, le texte rendu s’affiche comme contenu externe et s’ajoute au brouillon sans envoi |
| AC-87.2 | une tentative d’autorisation en cours sur ce serveur | j’annule depuis inser puis reviens aux réglages | le serveur reste non connecté, le lien n’est plus ouvrable et les journaux ne contiennent ni jeton ni lien complet |
| AC-87.3 | un formulaire de prompt ouvert et un brouillon existant | je révoque l’autorisation avant l’insertion | la liste et l’aperçu sont écartés, la liste relue est vide et le brouillon reste intact |

**SC-087 · Test mesurable** — Sur Kernel 0.6.8 réel, une autorisation aboutie donne une insertion et zéro envoi. Annulation et révocation donnent zéro prompt utilisable. Zéro jeton dans les journaux d’inser et du Kernel relus.

**Dépendances** — Aucun contrat amont : les méthodes sont annoncées par 0.6.1 et 0.6.8. Un serveur MCP de recette qui exige une autorisation, à choisir par le propriétaire : serveur témoin local ou service tiers avec compte d’essai. Navigateur par défaut du Mac de recette. Si le serveur ne permet pas de provoquer l’expiration, elle reste prouvée par test (délai local de 10 minutes).

**Preuve de clôture** — Kernel 0.6.8 réel, vrai serveur MCP et vrai navigateur, captures FR et EN du formulaire, de l’aperçu, de l’insertion, de l’annulation et de la révocation, journaux relus. `AuthFixture` et `INSER_MOCK_MCP=presence` ne comptent pas.

[Découpage](tasks.md#us87) · [Recette](quickstart.md#us87)

<a id="us88"></a>

## US88 · Déclencher un travail depuis un vrai événement · P2 · à trancher + c

En tant que responsable d’intégration, je veux qu’un vrai échec de CI sur mon dépôt prépare un seul brouillon dans inser afin de ne plus dépendre du double de livraison.

**Reprend** — [DEV-INS-65](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-65)

**Pourquoi ce rang** — Filtre, destination, déduplication, reprise et éditeur versionné sont prouvés sur le double de livraison, en recette GPUI FR et EN (US41). En production, `UpstreamProvider` ne prouve ni identité ni livraison et refuse tout ([triggers.rs](../../../../crates/inser-core/src/harness/triggers.rs), [docs/regles-evenements.md](../../../../docs/regles-evenements.md)). Aucun connecteur, aucune installation, aucun point d’entrée HTTP : le `Dispatcher` n’est ouvert que par les tests et le double, jamais par le service, et l’éditeur de règles ne s’ouvre pas hors de la console du double.

**FR-088** — Le service du profil reçoit les livraisons d’au moins un connecteur réel qui prouve l’identité et l’identifiant stable de livraison, et ne prépare qu’un brouillon par événement admis. L’exécution bornée reste refusée tant que l’hôte n’offre pas l’admission idempotente de US61.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-88.1 | un dépôt GitHub d’essai relié par le connecteur retenu et une règle sur l’échec de CI | GitHub relivre trois fois la même livraison | un seul brouillon apparaît, les deux répétitions sont identifiées et rien n’est publié vers GitHub |
| AC-88.2 | une livraison à signature fausse, trop ancienne, hors périmètre ou issue de la règle elle-même | le service la reçoit | elle est refusée avec un motif expurgé, aucune session n’est ouverte et le corps n’est pas lu sans signature valide |
| AC-88.3 | le service tué entre l’enregistrement d’une livraison et la préparation, puis la source révoquée | le service redémarre et une nouvelle livraison arrive | l’admission est réconciliée sans second brouillon et la nouvelle livraison est refusée comme révoquée |

**SC-088 · Test mesurable** — Sur le dépôt d’essai, trois livraisons identiques et quatre non admissibles donnent un brouillon, zéro session et zéro écriture vers la source. Une coupure du service pendant l’examen ne crée aucun doublon.

**Dépendances** — Décision du propriétaire à trancher : point d’entrée exposé par le service d’inser, relais hébergé qui transmet les livraisons signées, ou relève authentifiée sans point d’entrée. Si le service s’expose, réutiliser la décision de transport de US62 (T304) sans la refaire. Compte et dépôt GitHub d’essai partagés avec US55 et US56, autorisation de créer le webhook ou l’application. Le mode exécution dépend de US61 et d’AMONT-5, non repris ici.

**Preuve de clôture** — Réel : vraies livraisons GitHub reçues par le service réel, journal des livraisons, captures FR et EN de l’historique de la règle. Les tests du double et la console de recette ne suffisent pas.

[Découpage](tasks.md#us88) · [Recette](quickstart.md#us88)

<a id="us89"></a>

## US89 · Serveur MCP lu par un vrai assistant sur un vrai Kernel · P2 · a + c

En tant qu’utilisatrice d’un autre assistant, je veux qu’il suive mes vraies sessions d’inser par le serveur MCP afin de vérifier que l’accès en lecture tient avec un client que je n’ai pas écrit.

**Reprend** — [DEV-INS-66](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-66)

**Pourquoi ce rang** — Le serveur de lecture est prouvé dans la vraie application avec deux clients Unix écrits pour la recette, en FR et EN (US42). Les sessions exposées venaient du harness simulé et aucun assistant tiers n’a servi de client. La commande proposée au client reste `nc -U <chemin>` alors que le pont `bridge_unix` existe dans [transport.rs](../../../../crates/inser-core/src/control_mcp/transport.rs) ([docs/controle-mcp.md](../../../../docs/controle-mcp.md)). « Les agents ne sont pas interrompus » par un retrait n’est vérifié que sur double.

**FR-089** — Un assistant tiers réel se branche par la commande que montrent les réglages et lit les sessions d’un profil servi par le Kernel réel, dans les limites de son autorisation. Retirer ce client n’interrompt aucun tour réel.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-89.1 | un assistant tiers réel configuré avec la commande affichée par inser et un profil servi par le Kernel réel | il liste les sessions puis demande le statut d’une session du projet admis | seuls identifiants opaques, états et compteurs admis apparaissent, sans titre, transcript ni chemin |
| AC-89.2 | le même assistant | il demande un projet exclu, un historique non accordé ou une mutation | il reçoit un code neutre et la raison n’est lisible que dans le journal des refus des réglages |
| AC-89.3 | un tour réel en cours sur le Kernel et deux clients sur des projets disjoints | je retire le premier client pendant une lecture paginée | sa page suivante est refusée, le second lit encore et le tour réel va à son terme |

**SC-089 · Test mesurable** — Deux clients réels, dont au moins un assistant tiers, sur deux projets disjoints : zéro donnée croisée, zéro tour interrompu par le retrait, version de protocole négociée consignée.

**Dépendances** — Compte d’essai pour l’assistant tiers (Claude Code ou Codex). Kernel réel installé sur un profil jetable. À trancher avec le propriétaire : garder `nc -U` ou proposer un pont fourni par inser ; aucune voie Windows (suspendu).

**Preuve de clôture** — Réel : assistant tiers réel, Kernel réel, journal des échanges sans contenu sensible, captures FR et EN des réglages et du journal des refus. Les clients de recette sur harness simulé ne suffisent pas.

[Découpage](tasks.md#us89) · [Recette](quickstart.md#us89)

<a id="us90"></a>

## US90 · Actions MCP sur le vrai Kernel, arrêt ciblé et provenance · P2 · b + a

En tant que développeur qui coordonne plusieurs assistants, je veux qu’une action approuvée depuis un client MCP vise exactement le tour prévu sur mon vrai harness afin de ne jamais arrêter le mauvais travail.

**Reprend** — [DEV-INS-67](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-67)

**Pourquoi ce rang** — Créer, envoyer, guider et arrêter depuis un client MCP sont prouvés avec de vrais clients Unix mais un harness et des moteurs simulés (US43, [docs/actions-mcp.md](../../../../docs/actions-mcp.md)). `harness_stop` reçoit la tâche seule : `stop_with_ack` vérifie le tour juste avant l’appel ([connect.rs](../../../../crates/inser-agents/src/store/connect.rs)), sans garantie atomique de l’hôte. Droits, demandes et reçus vivent en mémoire et disparaissent au redémarrage d’inser. La provenance n’apparaît que sur la carte du Board, pas dans le fil.

**FR-090** — Un arrêt demandé par un client MCP ne s’exécute que si l’hôte refuse atomiquement un tour différent de celui approuvé. Le fil d’une session créée ou guidée depuis MCP marque durablement le client d’origine, et un redémarrage d’inser ne rejoue aucune demande.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-90.1 | un Kernel candidat qui annonce l’arrêt ciblé et un tour approuvé pour arrêt | un nouveau tour commence entre l’accord et l’effet | l’hôte refuse, le reçu passe à `turn_changed` et le nouveau tour continue |
| AC-90.2 | une session créée par un client MCP puis guidée après accord sur le Kernel réel | j’ouvre son fil, avant et après un redémarrage d’inser | le message de départ et la consigne portent le nom local du client et la demande d’origine |
| AC-90.3 | une demande approuvée dont l’effet est incertain au moment où inser s’arrête | inser redémarre et le client renvoie la même clé | aucun effet n’est rejoué et la réponse suit la règle de persistance retenue |

**SC-090 · Test mesurable** — Sur Kernel candidat, dix arrêts visant un tour périmé donnent dix refus et zéro tour arrêté à tort. Trois demandes de création identiques avant et après redémarrage donnent une seule session, marquée dans son fil.

**Dépendances** — AMONT-15 (proposé) : AMONT-2 ne couvre que l’annulation et le rétablissement, aucun contrat existant ne cible le tour à l’arrêt. Point à trancher : persister droits et reçus, ce qui contredit le principe « rien ne survit à la fermeture » de US42, ou garder la mémoire seule et s’appuyer sur la provenance écrite dans le fil. Point à trancher : sur 0.6.1 et 0.6.8, garder `stop_turn` avec sa limite affichée ou le retirer. Moteur réel sur compte d’essai, ou moteur local déterministe annoncé par le Kernel.

**Preuve de clôture** — Kernel réel candidat pour AC-90.1, Kernel réel installé pour AC-90.2 et AC-90.3, vrais clients MCP, captures FR et EN du Board et du fil. Les tests sur harness simulé ne suffisent pas.

[Découpage](tasks.md#us90) · [Recette](quickstart.md#us90)

<a id="us91"></a>

## US91 · Bibliothèque : conflit, source manquante et retrait d’accès à l’écran · P2 · a + c

En tant que responsable d’équipe, je veux voir à l’écran un conflit entre deux auteurs, une source manquante et un collègue retiré afin de faire confiance à la bibliothèque au-delà des tests.

**Reprend** — [DEV-INS-70](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-70)

**Pourquoi ce rang** — Versions immuables, restauration, recherche et export sont prouvés dans la vraie application en FR et EN (US46). Conflit, source manquante et retrait d’accès ne le sont que par des tests à deux instances sur le même disque. Dans l’application, la bibliothèque est rangée par empreinte de profil ([library.rs](../../../../crates/inser-agents-shell/src/session_panel/dashboard/library.rs)) et `Library::grant` et `Library::revoke` ([library.rs](../../../../crates/inser-core/src/store/library.rs)) ne sont appelés que par les tests : aucun parcours ne met deux identités sur une même bibliothèque.

**FR-091** — Les trois cas de AC-46.2 et AC-46.3 se jouent dans la vraie application avec deux identités sur une même bibliothèque, selon le cadre retenu par le propriétaire. Aucun écrasement et aucune fuite dans la recherche.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-91.1 | une pièce d’une version supprimée du disque | je pars de cette version pour en enregistrer une nouvelle | les éléments manquants sont signalés à l’écran et aucune version incomplète n’est publiée |
| AC-91.2 | deux auteurs ouverts sur la même version de base | le second valide après le premier | le conflit propose la comparaison ou une variante et aucune des deux versions n’est écrasée |
| AC-91.3 | un collègue retiré du projet par le propriétaire | il rouvre la bibliothèque et cherche le titre d’une version privée | rien n’est trouvé ni lisible pour lui et le propriétaire lit encore la dernière version complète |

**SC-091 · Test mesurable** — Avec deux identités : trois cas joués à l’écran, zéro version écrasée, zéro résultat privé dans la recherche du collègue retiré, empreintes des versions identiques avant et après.

**Dépendances** — Point à trancher par le propriétaire : soit un cadre local à deux identités (bibliothèque partagée entre deux profils et gestion minimale des membres par le propriétaire), soit requalifier AC-46.2 et AC-46.3 au périmètre d’une seule identité et renvoyer le multi-utilisateur à un service futur. Second profil ou second compte macOS selon le choix. NFS, SMB, dossiers synchronisés et Windows restent hors lot.

**Preuve de clôture** — Réel : vraie application, deux identités, fichiers sur disque relus, captures FR et EN des trois cas. Les tests de [library_tests.rs](../../../../crates/inser-agents/src/review/files/library_tests.rs) et les essais à deux instances sans écran ne suffisent pas.

[Découpage](tasks.md#us91) · [Recette](quickstart.md#us91)

<a id="us92"></a>

## US92 · Document interactif produit par un vrai tour · P2 · a + c

En tant que relectrice, je veux ouvrir dans le fil un document produit par un vrai tour et le relire en français comme en anglais afin de vérifier les résultats sans fixture.

**Reprend** — [DEV-INS-71](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-71)

**Pourquoi ce rang** — Blocs typés, filtres, repli statique, notes privées et export de vue sont prouvés en FR sur une fixture synthétique (US47). Seul [fixture.rs](../../../../crates/inser-agents/src/review/files/document/fixture.rs) crée une pièce `document.json` : l’enregistrement d’une réponse ([library.rs](../../../../crates/inser-agents/src/review/files/library.rs)) ne retient que du texte et des images, donc aucun tour ne produit de document. La recette EN ne couvre ni l’export ni la vue statique, refus et notes ne sont pas joués à l’écran, et les fenêtres de document n’exposent rien à l’accessibilité. Le transfert vers le compositeur est fait (`on_document_handoff` dans [composer.rs](../../../../crates/inser-agents-ui/src/thread/composer.rs)), mais [docs/document-interactif.md](../../../../docs/document-interactif.md) dit encore « Ce branchement reste à faire ».

**FR-092** — Une réponse d’un vrai tour qui contient un document au format retenu s’enregistre avec sa pièce `document.json` et s’ouvre sous son message. La vue de document expose ses blocs, notes, refus et export à l’accessibilité, en français et en anglais.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-92.1 | un vrai tour sur le Kernel réel dont la réponse contient un rapport au format retenu | j’enregistre la réponse dans la bibliothèque | « Ouvrir le document · v1 » apparaît sous le message d’origine et le document s’ouvre dans le fil |
| AC-92.2 | ce document ouvert en anglais | je filtre, exporte la vue puis passe en vue statique | l’export porte la version et les filtres et la vue statique se lit comme en français |
| AC-92.3 | un formulaire qui demande un outil et un bloc annoté par le premier lecteur | je refuse la demande puis relis le document chez le second lecteur | l’empreinte de la bibliothèque est inchangée et la note n’apparaît ni chez le second lecteur ni dans l’export |

**SC-092 · Test mesurable** — Un document produit par un vrai tour, rejoué en FR et EN : export et vue statique dans les deux langues, un refus à zéro écriture, une note privée invisible ailleurs, arbre d’accessibilité non vide.

**Dépendances** — Point à trancher : la forme sous laquelle un tour produit le document (bloc dédié dans la réponse ou fichier joint proposé au formulaire d’enregistrement), sans nouvelle permission pour le document. Kernel réel et moteur réel sur compte d’essai, ou moteur local déterministe annoncé par le Kernel.

**Preuve de clôture** — Réel : Kernel réel, document issu d’un vrai tour, recette pilotée par l’arbre d’accessibilité, captures FR et EN, empreinte de la bibliothèque avant et après le refus. La fixture synthétique ne suffit pas.

[Découpage](tasks.md#us92) · [Recette](quickstart.md#us92)

<a id="us93"></a>

## US93 · Partager une version avec un invité réel · P2 · à trancher + c

En tant que responsable de livraison, je veux qu’un invité ouvre depuis son propre poste le lien d’une version et y laisse un retour afin de recueillir un avis sans ouvrir mon espace de travail.

**Reprend** — [DEV-INS-72](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-72)

**Pourquoi ce rang** — Aperçu expurgé, version figée, droit, expiration, révocation et contrat `inser.guest/1` sont prouvés en simulation locale, en FR et EN (US48). Aucun service de partage n’existe : les liens `inser-simulation://` ne s’ouvrent que dans le lecteur simulé du même poste et un partage réel est refusé `noService` ([docs/partage-version.md](../../../../docs/partage-version.md), [guest.rs](../../../../crates/inser-core/src/harness/guest.rs)). Partage en commentaire, v3 après partage et révocation pendant la saisie ne sont joués qu’en tests GPUI.

**FR-093** — Un lien invité s’ouvre hors du poste du propriétaire, dans un lecteur Web, par le service retenu, et n’expose que `guest.open`, `guest.piece` et `guest.comment` sur la version partagée. Révocation et expiration s’appliquent dès l’action suivante de l’invité.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-93.1 | une v2 partagée en commentaire par le service retenu puis une v3 créée | l’invité ouvre le lien dans un navigateur sur un autre poste et commente une zone | il ne voit que la v2 et son retour apparaît sur la v2 chez le propriétaire, sans accès au fil ni aux outils |
| AC-93.2 | un lien en lecture seule | l’invité tente de commenter ou de demander une autre version | il reçoit `readOnly` ou `outside` sans chemin, identifiant ni contenu hors partage |
| AC-93.3 | le lien révoqué depuis le poste pendant que l’invité écrit | il valide puis recharge | le commentaire est refusé, son brouillon reste copiable et les retours déjà admis restent visibles au propriétaire |

**SC-093 · Test mesurable** — Depuis un poste distinct, un lien v2 donne zéro accès à la v3 et au fil. Après révocation ou expiration, la lecture et le commentaire suivants sont refusés, et zéro retour admis n’est perdu.

**Dépendances** — Décision du propriétaire à trancher : service de partage porté par le service d’inser ou relais hébergé qui ne reçoit que la vue expurgée et figée. Si le service d’inser s’expose, la décision de transport de US62 (T304) s’applique sans être refaite ; un invité reste distinct d’un appareil associé et n’utilise jamais `inser.attach/1`. Autorisation d’exposer un point d’accès, second poste ou navigateur hors du poste. Le lecteur invité mobile relève du lot mobile.

**Preuve de clôture** — Réel : service retenu, invité sur un poste distinct, journal des accès sans secret, captures FR et EN côté propriétaire et côté invité. Le lecteur simulé `inser-simulation://` ne suffit pas.

[Découpage](tasks.md#us93) · [Recette](quickstart.md#us93)

<a id="windows-standby"></a>

## Windows (standby)

Décision du 17 décembre 2026 : le volet Windows est suspendu. Le code Windows existant est conservé tel quel, sans exécution réelle. Aucune US active. Les commentaires prêts à poster sont dans le dossier de suivi OpenTrack (`proofs/windows-standby-comments.json`).

| Ticket | Critère suspendu | Condition de reprise |
|---|---|---|
| [DEV-INS-9](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-9) | Portage sur le paquet `x86_64-pc-windows-msvc`, défaut amont relevé sous Windows (#239). | Correctif amont publié et poste Windows x64 autorisé. |
| [DEV-INS-15](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-15) | Kernel sur Windows x64 : premier lancement, mise à jour, preuve par système. | Paquet Windows publié et vérifié, poste Windows autorisé. |
| [DEV-INS-20](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-20) | Non-régression Windows du lot 04 ([recette du lot](../004-environnements/quickstart.md)). | Même poste, après DEV-INS-15. |
| [DEV-INS-46](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-46) | Cas T109 propres à Windows ([tâches du lot 04](../004-environnements/tasks.md#us22)). | Même poste. Le chemin Windows de détection des ports n’est pas modifié d’ici là. |
| [DEV-INS-83](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-83) | Couples parcours × Windows de [.usecase/parcours.md](../../../../.usecase/parcours.md) et validation du Kernel sur Windows. | Lot Windows dédié rédigé à la reprise. |
| [DEV-INS-12](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-12) | Suite notée « étendre au poste Windows autorisé ». | Même poste. Le ticket reste clos sur Mac. |

**Reprise.** Rouvrir un lot Windows dédié quand trois conditions sont réunies : décision du propriétaire, poste Windows x64 autorisé et paquet Kernel Windows publié sans le défaut #239. Le lot reprend alors ces critères, sans réécrire les preuves Mac.

<a id="mobile-reporte"></a>

## Mobile (reporté)

Décision du 16 décembre 2026, confirmée le 17 : l’application mobile est reportée. Le travail déjà recetté est pourtant dans `main` depuis `20fb44a` : le contrat `inser.mobile/1` ([mobile.rs](../../../../crates/inser-core/src/harness/mobile.rs)), l’association côté poste et ses vecteurs (`mobile/contract/pairing`), le client SwiftUI (`mobile/apple`) et le client Android (`mobile/android`). Aucun client n’est publié. Le suivi des sessions (MOB-05) n’a aucune preuve : son patch est archivé dans le dossier de suivi (`patches/archive/I77-C01.patch.gz`). Aucune US active. Depuis le 17 décembre, le mobile forme un lot à part dans OpenTrack : parent [DEV-INS-69](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-69), renommé « [Mobile · Lot] » et détaché du lot 08, enfants DEV-INS-73 à 82. Aucune US de ce lot 09, extension comprise, ne porte de critère mobile.

| Ticket | Critère suspendu |
|---|---|
| [DEV-INS-69](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-69) · [US45](../008-distance-partage/spec.md#us45) | Piloter inser sur iPhone, iPad et Android. |
| [DEV-INS-73](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-73) | Contrat mobile versionné et deux hôtes simulés : livré dans `main`, à garder stable. |
| [DEV-INS-74](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-74) | Association d’un appareil et droits depuis le poste : livrée dans `main`, recette D39 à rejouer à la reprise. |
| [DEV-INS-75](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-75) · [DEV-INS-76](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-76) | Clients iPhone, iPad et Android dans `main`, non publiés : signature et distribution de test à la reprise. |
| [DEV-INS-77](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-77) à [DEV-INS-82](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-82) | Sessions, brouillon, diff, notifications, révocation et recette complète sur appareils. |

**Reprise.** Après [US62](#us62) avec un transport réel, car le mobile réutilise le même rattachement. Il faut aussi un compte Apple Developer pour la distribution de test, une clé de signature Android et des appareils de recette autorisés. Seul MOB-05 repart d’un patch archivé, à rejouer sur la révision de reprise sans supposer qu’il s’applique tel quel.

## Hors périmètre et décisions conservées

- **Lecture GitHub anonyme** — volontairement absente. Une identité est requise pour lire une PR. Ce lot ne la rouvre pas.
- **Outil de test** — `mcp-app-desktop` retire « Voir » des noms accessibles qu’il rapporte. Le défaut est dans l’outil, pas dans inser. À signaler à son mainteneur, hors de ce projet OpenTrack.
- **Appareils physiques** — toujours refusés par le panneau Appareils.
