# Onglet « Aperçu » de la colonne de droite (US23)

[Récit US23](features/parite-agents/004-environnements/spec.md#us23) · [Contrat](features/parite-agents/004-environnements/contracts/environnements.md#us23) · [Moteur et protocole](apercu-session.md) · [Tâches T113, T115, T117](features/parite-agents/004-environnements/tasks.md#us23)

Cette page décrit l'étape « onglets et surface » (T113, T115 et T117). Elle s'appuie sur le contrat natif `inser_core::backend::preview`, décrit dans [apercu-session.md](apercu-session.md).

L'onglet reste une vue GPUI. Il n'y a ni webview ni JavaScript. Les images PNG du moteur hors processus sont dessinées dans la colonne de travail. Les gestes de l'utilisateur sont renvoyés au moteur.

## Code

| Couche | Fichier | Rôle |
| --- | --- | --- |
| Onglet | `crates/inser-agents/src/review/tabs.rs` | `ReviewTab::Preview { id }`, clé `preview-<id>`, proposé quel que soit le harness |
| Logique | `crates/inser-agents/src/review/preview.rs` | hôte injectable, point d'ouverture, store `PreviewTabs` (une poignée `PreviewTab` par onglet) |
| Double | `crates/inser-agents/src/review/preview/double.rs` | `FakeEngine` et `FakeControl`, petit navigateur en mémoire pour les essais (aucun processus) |
| Vue | `crates/inser-agents-ui/src/review/preview.rs` | `PreviewPane` : barre, ligne d'état, surface, états |
| Colonne | `crates/inser-agents-shell/src/context_panel.rs` | libellé et icône, montage de la vue, libération à la fermeture, premier plan |
| Fiche | `crates/inser-agents-shell/src/session_panel/servers.rs` | bouton « Prévisualiser », revérification au clic, signal du relevé US22 |

## Activer le moteur local

### Installation et choix du profil (US79, décision D1 révisée)

Sur Mac, le propriétaire installe et met à jour le moteur séparément. Inser ne livre aucun navigateur, ne cherche pas de programme sur la machine et ne télécharge rien pour l’aperçu.

1. Obtenir auprès de l’éditeur une distribution de `chrome-headless-shell` pour ce Mac. Extraire le dossier complet, par exemple sous `~/Applications/`, en dehors des projets, des dossiers de session, des espaces de travail et des données d’Inser. Garder les fichiers qui accompagnent l’exécutable.
2. Ouvrir **Réglages › Agents › Moteur d’aperçu** (**Settings › Agents › Preview engine**). Saisir le chemin absolu du fichier, par exemple `/Users/alex/Applications/chrome-headless-shell-mac-arm64/chrome-headless-shell`. Ne pas saisir de guillemets, de `~` ni d’arguments.
3. Choisir **Enregistrer** ou valider par Entrée. La saisie seule ne modifie rien. La validation ne lance rien. Pour remplacer le choix, saisir un autre chemin et enregistrer. **Effacer** retire le choix du profil. Un refus de validation conserve le choix précédent.
4. Depuis la fiche d’une session, revérifier le serveur et choisir **Prévisualiser**. Un changement du profil s’applique à la prochaine ouverture ou relance du moteur. Il ne ferme aucun aperçu et ne retire aucune preuve en cours.

Le chemin et l’identité du fichier sont conservés dans le profil local du bureau, sous `agents/inser.agents.previewEngine.json`. Le moteur doit être un fichier ordinaire exécutable, appartenant à l’utilisateur ou à root, sans lien physique supplémentaire, sans droit d’écriture pour le groupe ou les autres, dans un dossier non modifiable par tous. Après une mise à jour ou un remplacement du fichier, vérifier sa provenance puis enregistrer à nouveau le chemin.

L’option de démarrage `--preview-engine=/chemin/absolu/chrome-headless-shell`, donnée une seule fois avant `--`, l’emporte sur le profil. Si elle est vide, répétée ou refusée, Inser signale le refus et n’utilise pas le profil. Relancer sans cette option pour retrouver le choix enregistré. Un argument après `--` ne sélectionne aucun moteur.

L’hôte (`crates/inser-app/src/preview.rs`) fixe les arguments du processus. Les pages, projets et sessions ne peuvent pas choisir de programme. Les racines connues sont revues quand elles changent. Le fichier est contrôlé à l’ouverture, à la reprise et avant chaque exécution. Sans moteur utilisable, l’onglet affiche le motif et propose l’ouverture externe après un clic explicite. Le navigateur externe peut utiliser son profil courant. À chaque lancement, le processus d’aperçu doit démontrer ses capacités de sélection, de diagnostic et de relevé des champs ([Preuve web](preuve-web.md)).

Une saisie non enregistrée reste dans sa fenêtre pendant la reconnexion. Si une autre fenêtre a changé le choix, copie ta saisie puis rouvre la page pour vérifier le nouveau chemin avant de le remplacer.

Une reconnexion ne lève pas les interdictions déjà connues. Pour actualiser les projets de confiance, rouvre leur page sur le profil concerné. Inser contrôle aussi les copies adoptées de tous les profils du bureau. Si le profil du harness reste inconnu, reconnecte-le. Si un index d’import est illisible, vérifie ses droits et son intégrité avant de réessayer.

Le relevé des champs (US79) retient chaque image le temps de situer les champs de saisie, 1 s au plus pour le relevé en cours ; deux autres images peuvent attendre derrière lui. Une page lente à relever affiche donc ses images un peu plus tard. Le relevé parcourt tout le document à chaque image, même sans champ, et un PDF, un média ou une image intégrés sans document accessible restent opaques : leur ajout est bloqué tant qu’ils ne sont pas masqués. U79-B01 : rien n’est jugé visible, un cadre caché ou rogné est aussi opaque (« Masquer ce cadre » le couvre exactement). L’image fixe d’une preuve vient d’une capture vérifiée (relevé, image neuve, relevé ; une seconde tentative, puis un refus motivé), sauf une image de la prise choisie à sa place. U79-B02 : l’attente d’une capture est bornée à 8 s dès la demande, et une demande que le processus refuse à l’envoi échoue aussitôt. Une image dont les relevés diffèrent est suivie, quand le pilote est libre, d’une capture vérifiée de relance : sur une page dont un champ bouge sans cesse, ces captures s’enchaînent (coût non mesuré).

L’hôte conserve les profils temporaires dans `preview-profiles` sous les données locales de l’application. Il ne récupère au démarrage que les dossiers abandonnés depuis au moins une heure, correctement marqués et sans détenteur du verrou. Remplacer ou retirer l’hôte ferme les anciens aperçus et laisse chaque onglet prêt à rouvrir.

## Point d'ouverture depuis la fiche

`inser_agents::review::preview::open_verified(cx, task_id, link: VerifiedLink) -> u64`

- `link` doit sortir d'une revérification au clic :
  - `check_server` pour un serveur relevé ;
  - `check_manual` pour une adresse saisie, et seulement si le relevé l'attribue à la session (`ManualMatch::Session`).
- Le lien est revérifié avant tout lancement : session, fraîcheur `SURVEY_FRESH_MS`, boucle locale stricte, origine. Un lien refusé ne propose rien, pas même l'ouverture externe.
- Une origine déjà ouverte dans la session est montrée telle quelle. Un onglet fermé ou refusé de la même origine est rouvert : c'est le même onglet de la colonne qui reprend. Sinon, un nouvel onglet est créé.
- L'onglet est affiché dans la colonne de la session, et la colonne s'ouvre.

Dans la fiche :

- chaque serveur ouvrable a deux boutons :
  - `agents-sp-server-preview-<n>` (« Prévisualiser … dans inser après revérification ») ;
  - `agents-sp-server-open-<n>` (« Ouvrir … dans le navigateur externe après revérification ») ;
- une adresse manuelle attribuée a en plus `agents-sp-server-manual-preview`. Non attribuée, elle ne propose que le navigateur externe. Si l'attribution disparaît au clic, la fiche l'explique et n'ouvre rien ;
- sans moteur utilisable, la note `agents-sp-server-preview-unavailable` le dit ;
- chaque relevé réussi appelle `PreviewTabs::survey_seen`. Un aperçu vérifié dont le processus n'écoute plus à son origine se fige (`ServerUnreachable`), et seul cet onglet est touché.

## Cycle d'un onglet (`PreviewTabs`)

| Phase | Entrée | Ce que montre la vue |
| --- | --- | --- |
| `Opening` | `open_link`, `reopen` | « Ouverture de l'aperçu… » |
| `Open` | réponse de `PreviewHost::open` | image, état publié (`Starting`, `Loading`, `Live`, `Blocked`, `Frozen`, `Closed`) |
| `Refused(OpenRefusal)` | lien refusé ou moteur indisponible | raison ; repli externe et « Réessayer » seulement pour `Unavailable` |
| `Closed(CloseReason)` | hôte remplacé ou désactivé, moteur fermé | raison et « Rouvrir » |

Les fermetures et libérations :

- `close(id)` : appelé par la colonne pour un onglet fermé (croix, Suppr, Ctrl+W, clic du milieu, menu). Il ferme la poignée sur le runtime de `Core`. Le moteur et le profil de cet onglet sont libérés, jamais le serveur, que l'API ne connaît pas.
- `reconcile(keep)` : à chaque rendu de la colonne, un aperçu dont l'onglet ou la session a disparu par un autre chemin est libéré (session supprimée ou remplacée).
- Réponse tardive : une réponse d'ouverture arrivée après une fermeture, un remplacement d'hôte ou une réouverture est libérée aussitôt (`attempt`, `epoch`).
- `show_in(viewer, shown)` : chaque panneau (fenêtre) déclare la session et l'aperçu qu'il montre. Un aperçu reçoit des images tant qu'un panneau au moins le montre. Un panneau fermé se retire.
- `decide` : une seule décision par navigation suspendue. L'ouverture externe choisie a lieu une fois.
- `resume` : reprise explicite d'un onglet figé, pour lui seul. Le moteur est relancé avec le même profil, ou la dernière adresse admise est rechargée.

## Clavier, souris, taille

- Surface (`preview-surface`, contexte clavier `PreviewSurface`) :
  - un clic la focalise ;
  - le texte validé passe par le gestionnaire de saisie de GPUI (IME terminée) ;
  - les touches passent par `page_key` ;
  - les raccourcis du fil situés derrière sont neutralisés : Tab, Maj+Tab, Échap, Entrée, flèches, Début, Fin, PgPréc, PgSuiv, Retour arrière, Suppr, Espace, Alt+PgPréc et Alt+PgSuiv ;
  - U79-B02 : pendant la relecture d’une preuve, rien n’est transmis à la page ; Tab et Maj+Tab parcourent les boutons de la relecture, Entrée et Espace les activent ;
  - Ctrl/⌘+F, A, Z et Maj+Z vont à la page ;
  - Ctrl/⌘+L place le focus dans l'adresse ;
  - les raccourcis globaux de la fenêtre restent à l'app : palette, Ctrl/⌘+1…9, Ctrl/⌘+W, Ctrl/⌘+T.
- Adresse (`preview-address`) :
  - Entrée charge l'adresse saisie : un chemin `/…` reste dans l'origine, une adresse sans schéma reçoit `http://` ;
  - une origine étrangère attend une décision ;
  - le focus revient ensuite à la surface ;
  - Échap rend l'adresse courante et le focus.
- Souris :
  - les coordonnées sont ramenées aux pixels CSS (`to_css`) ;
  - l'image est dessinée à sa taille CSS en haut à gauche : ce qu'on voit est ce qu'on clique ;
  - le survol est transmis au plus toutes les 40 ms ;
  - la molette est convertie en pixels (`scroll_delta`, une ligne vaut 40 px).
- Taille :
  - la surface est mesurée à chaque image ;
  - la nouvelle page part après 120 ms (`RESIZE_DEBOUNCE`), bornée par `Viewport::clamped` (64 à 4096 px, échelle de la fenêtre de 100 à 300 %) ;
  - U23-A01 : pendant une capture vérifiée, la taille attend la réponse de son image (Chrome restaure sinon l’ancienne émulation) ; l’image de l’ancienne vue reste affichée, grisée, jusqu’à la première image de la nouvelle ([Preuve web](preuve-web.md), « U23-A01 ») ;
  - U23-A02 : le pilote annonce chaque vue prise en compte (`EngineEvent::Resized`) ; l’onglet écarte les images d’avant, même de mêmes proportions, et refuse la sélection sur une image périmée en disant pourquoi ([Preuve web](preuve-web.md), « U23-A02 ») ;
  - U23-A03 à A05 · Seule une image qui prouve la nouvelle taille permet de l’annoncer. Si Chrome ne répond pas, la dernière demande est renvoyée une fois après 5 s. Sans remplacement d’une image écartée pendant une capture, la ligne d’état affiche « Image périmée » dès la fin de cette capture ou après une seconde, au premier des deux termes ([Preuve web](preuve-web.md), « U23-A03 à A05 »).
- Images :
  - les images peuvent déjà correspondre à la taille CSS de la page, même sur Retina. L’échelle de la fenêtre s’applique uniquement à une image physique. Les clics restent en pixels CSS ;
  - une conversion PNG vers `gpui::Image` par couple (onglet, génération, image) ;
  - l'image remplacée quitte le cache de GPUI (`remove_asset`), ainsi que la dernière à la fermeture de la vue.

## Sélecteurs accessibles (tests montés et E2E)

| Sélecteur | Rôle | Libellé EN / FR |
| --- | --- | --- |
| `preview-bar` | Group | Preview navigation / Navigation de l'aperçu |
| `preview-back`, `preview-forward`, `preview-reload` | Button (désactivé exposé) | Back, Forward, Reload / Précédent, Suivant, Actualiser |
| `preview-address` | Group | Address: `<url>` / Adresse : `<url>` |
| `preview-copy` | Button | Copy address / Copier l'adresse, puis Address copied / Adresse copiée |
| `preview-external` | Button | Open in external browser / Ouvrir dans le navigateur externe |
| `preview-status` | Status | `<état> · <origine> · <mode>[ · saisie dans <élément>]` |
| `preview-notice` | Alert | dernier refus (`InputRefusal::text`) |
| `preview-surface` | Group | Page preview of `<origine>` / Aperçu de la page de `<origine>` |
| `preview-frame` | Image | Page image / Image de la page ; figée : Frozen image of the page / Image figée de la page |
| `preview-loading` | Status | Opening the preview… / état du moteur |
| `preview-refused`, `preview-refused-text`, `preview-external-note`, `preview-refused-hint` | Alert, Label | `OpenRefusal::text` et explications |
| `preview-external-fallback` | Button | Open in external browser / Ouvrir dans le navigateur externe |
| `preview-reopen` | Button | Try again / Réessayer (refus), Reopen / Rouvrir (fermé) |
| `preview-decision`, `preview-decision-cause`, `preview-decision-origin`, `preview-decision-note` | Dialog, Heading, Label | `NavigationCause::text`, origine étrangère |
| `preview-stay`, `preview-open-external` | Button | Stay on this page / Rester sur cette page ; Open in external browser |
| `preview-frozen`, `preview-resume` | Alert, Button | `FreezeReason::text` ; Resume / Reprendre |
| `preview-closed`, `preview-closed-text` | Alert, Label | `CloseReason::text` |
| `preview-gone` | Label | This preview is closed. / Cet aperçu est fermé. |

Les boutons d'onglet de la colonne (`agents-ctx-tab-btn-preview-<id>`, `agents-ctx-tab-close-preview-<id>`) se retrouvent aussi par leurs libellés accessibles, notamment « Fermer l’onglet Aperçu ».

## Essais sur double et sur deux pages locales

Captures sans moteur réel, avec le double synthétique :

```rust
let (engine, control) = inser_agents::review::preview::double::FakeEngine::full();
set_preview_host(cx, Some(Arc::new(PreviewHost::new(Ok(Arc::new(engine)), profils_temporaires))));
let id = open_verified(cx, "desk-a", lien_vérifié_127_0_0_1);   // ou laisser l'hôte vide pour le refus
// Colonne réelle : ContextPanel monte PreviewPane pour ReviewTab::Preview { id }.
// Vue seule : cx.new(|cx| PreviewPane::new(id, "desk-a", window, cx)).
// États : control.kill(tab) (figée), control.emit(tab, EngineEvent::Popup { .. }) (décision),
// set_preview_host(cx, None) (fermée), store.navigate(id, "http://example.com/", cx) (hors origine).
```

Les tests montés de `crates/inser-agents-ui/src/review/preview/tests.rs` assemblent exactement ces états en 640 × 480. Leurs sélecteurs et libellés servent de référence aux captures.

Recette E2E locale avec le moteur réel (SC-023) :

1. Préparer deux serveurs témoins sur deux sessions (deux worktrees).
2. Depuis chaque fiche, `agents-sp-server-preview-0` ouvre un onglet.
3. Saisir des valeurs distinctes dans un formulaire de chaque page (`preview-surface` puis texte).
4. Revenir en arrière (`preview-back`) et changer la largeur de la colonne.
5. Interrompre le moteur de A (arrêt du processus `chrome-headless-shell` de A) : vérifier `preview-frozen`, puis `preview-resume`.
6. Vérifier que l'onglet et le serveur de B ne sont pas interrompus.
7. Fermer A : B continue.
8. Saisir une adresse étrangère : `preview-decision`. Vérifier « Rester », puis l'ouverture externe unique.
9. Retirer l'hôte : `preview-closed`, puis `preview-reopen`.
10. Répéter en français.

## Extension US24 (non implémentée)

`element_selection_offered(cx)` reste faux tant que le moteur n'annonce pas `EngineCapabilities::element_selection`. C'est le point de branchement prévu pour un bouton de sélection dans `preview-bar`. Ce bouton ajoutera une entrée de sélection née d'un geste dans la surface, qualifiée par la génération courante.

## Tests

Commandes :

```
cargo test --offline --locked -p inser-agents -p inser-agents-ui -p inser-agents-shell --lib -- preview review::tabs us23
cargo test --offline --locked -p inser-agents -p inser-agents-ui -p inser-agents-shell --lib
```

Ces deux commandes exercent le contrat natif (`PreviewHost` sur le runtime d'un `Core` aux dossiers temporaires) et le double `FakeEngine`. Aucun navigateur, processus, socket ni réseau. L'ouverture externe est enregistrée, et le presse-papiers est celui, simulé, de la plateforme de test.

- `review::tabs` : `us23_apercu_un_onglet_par_ouverture_et_par_session`.
- `review::preview` :
  - deux sessions indépendantes ;
  - moteur absent ou incompatible ;
  - décision hors origine sans double effet ;
  - perte du moteur et du serveur, puis reprise ;
  - hôte remplacé et ouverture périmée ;
  - premier plan multi-fenêtres et réconciliation ;
  - adresse saisie.
- `review::preview` (vue) :
  - surface interactive, barre et clavier ;
  - états FR/EN ;
  - raccourcis du fil bloqués ;
  - conversions ;
  - touches.
- `context_panel::preview_tests` : libellés et montage, libération à la fermeture, session supprimée, fenêtre fermée.
- `session_panel::servers` : fiche avec aperçu vérifié et externe distingué, adresse manuelle attribuée seulement.

## Limites

- Si Chrome intercepte une navigation pendant une capture, son codec peut invalider la capture en cours avant de traiter le refus de navigation. Si la réponse arrive dans cet intervalle, le codec renvoie `NotReady` et il faut redemander la capture.
- Après une panne du Journal initial, certaines lectures peuvent seules retrouver une copie distincte. Il peut s’agir d’une comparaison locale, d’une relecture de plan, de la liste de délégation ou de « Consulter le journal » lors d’un guidage. Cette copie ne rejoint les dossiers interdits au moteur qu’au prochain inventaire complet.
- Pendant l’inventaire qui suit une connexion, démarrer une session ou un chat latéral dans une copie de travail puis ouvrir aussitôt Réglages → Journal peut laisser cet inventaire incomplet. Le moteur d’aperçu est alors refusé avec le motif « vérification des projets et sessions du profil impossible », y compris un moteur extérieur aux projets. Reconnecter le harness relance l’inventaire et lève le refus.
- Après confirmation de la suppression d’un projet, une autre fenêtre peut encore créer un chat latéral sur une de ses sessions. Si le lot est en cours, ce chat peut rester orphelin.
- Les suppressions du lot ne sont pas atomiques côté hôte. Si l’une échoue, les précédentes restent effectives.
- Le test d’intégration du moteur sur deux pages de démonstration est décrit dans [Aperçu de session](apercu-session.md). Il exige un moteur fourni explicitement. Les tests de la vue utilisent un double. Vérifier séparément le rendu de la fenêtre.
- Pas de composition IME visible ni de copier-coller dans la page (presse-papiers exclu par le contrat). Seuls Ctrl/⌘+A, Z et Maj+Z sont transmis comme raccourcis de page.
- Le signal « serveur perdu » dépend des relevés de la fiche (lecture au clic, à la fermeture d'un terminal ou à l'ouverture de la fiche). Entre deux relevés, la perte n'est vue qu'à la navigation suivante.
- Fermer une fenêtre ne ferme pas ses aperçus : ils passent en arrière-plan et restent à leur session, comme les terminaux. Ils sont libérés quand l'onglet ou la session disparaît.
