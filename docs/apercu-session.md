# Aperçu de session · moteur local hors processus (US23)

[Récit US23](features/parite-agents/004-environnements/spec.md#us23) · [Contrat](features/parite-agents/004-environnements/contracts/environnements.md#us23) · [Tâches T113 à T117](features/parite-agents/004-environnements/tasks.md#us23)

Cette page décrit la première étape (T114, T116) : le moteur local, son contrat Rust dans `inser-core`, le double de test et le codec du moteur réel. Elle sert de contrat aux étapes suivantes : onglets dans `inser-agents` (T113, T115) et surface GPUI dans `inser-agents-ui` (T117). Rien ici n’affiche quoi que ce soit, il n’y a pas de webview ni de dépendance JavaScript côté client.

Code : `crates/inser-core/src/backend/preview.rs` et `crates/inser-core/src/backend/preview/`.

## Principe

- Un onglet d’aperçu ne s’ouvre que sur un `session_panel::servers::VerifiedLink` de la session (US22, `verify_server` ou `verify_manual`), relu depuis moins de `SURVEY_FRESH_MS`. Son origine (`VerifiedLink::origin`) est revérifiée en boucle locale stricte (`parse_manual_url`). C’est la seule origine admise. Le `LinkMode` (vérifié ou manuel) reste visible dans l’état.
- Un onglet a son propre processus de rendu et son propre profil vierge, dans un dossier propre à la session. Rien n’est partagé entre onglets ni entre sessions : cookies, historique, stockage, rappels, générations.
- Chaque navigation incrémente la `Generation` de l’onglet. Une image n’est acceptée qu’après la validation du document qui la porte. Les images des navigations antérieures sont écartées et comptées (`dropped_frames`).
- Toute navigation hors de l’origine reste suspendue avant d’être envoyée et remonte au client pour une décision explicite : adresse saisie, lien, redirection, nouvelle fenêtre ou validation inattendue. Les deux décisions possibles sont « rester » et « ouvrir dans le navigateur externe », identifiée par `ExternalOpen::label()`. Aucune décision ne fait entrer l’origine étrangère dans l’onglet. Une autre origine locale exige un nouveau lien vérifié.
- Si le moteur, le rendu ou le serveur s’arrête, la dernière image est conservée et signalée comme figée (`frame_is_stale`). La reprise est toujours explicite (`resume`), ne vise que cet onglet et ne touche jamais au serveur.
- Rien ne bloque GPUI : les entrées passent par une file bornée (`try_send`), l’état se lit par `watch` (`snapshot()` sans attente).


## Accès réseau de la page

Une page écrite par l’agent ne joint que ce Mac tant que tu n’as rien autorisé (DEV-INS-323). Le moteur lui-même ne sait résoudre que la boucle locale (`launch.rs`, `reach_args`) : images, scripts, `fetch`, WebSocket, workers, WebTransport, nouvelles fenêtres et adresses numériques compris. WebRTC a son propre chemin UDP, fermé à part.

- L’onglet nomme les sites bloqués, sous la barre d’état. « Masquer et garder bloqué » ferme l’avis, qui revient pour un nouveau site.
- « Autoriser pour cet onglet » vérifie à nouveau le serveur, relance le moteur sur la même page, puis l’état affiche « autres sites autorisés ». La saisie en cours dans la page est perdue.
- L’accord finit avec l’onglet. Un onglet fermé puis rouvert repart bloqué.
- Un site demandé depuis un worker ou un cadre d’une autre origine est bloqué, sans toujours être nommé.

L’onglet que l’agent pilote est plus strict : il ne joint que les serveurs du fil, sans accord possible ([navigateur-agent.md](navigateur-agent.md)).

Essai avec le vrai moteur, vers une écoute posée sur l’adresse réseau du Mac : `INSER_TEST_CHROME=… cargo test -p inser-core --lib -- --ignored dev_ins_323`.

## API exacte (`inser_core::backend::preview`)

### Hôte et onglet

```rust
pub struct PreviewHost;
impl PreviewHost {
    pub fn new(engine: Result<Arc<dyn RenderEngine>, UnavailableReason>, profiles: PathBuf) -> Self;
    pub fn availability(&self) -> Result<EngineCapabilities, UnavailableReason>;
    pub fn open_tabs(&self, session: &str) -> Vec<TabId>;
    pub async fn open(&self, request: OpenRequest<'_>) -> Result<PreviewTab, OpenRefusal>; // sur le runtime de Core
}
pub struct OpenRequest<'a> { pub session: &'a str, pub link: &'a VerifiedLink, pub viewport: Viewport, pub now_ms: i64 }

pub struct PreviewTab; // la lâcher ferme l'onglet (moteur et profil), jamais le serveur
impl PreviewTab {
    pub fn id(&self) -> TabId;
    pub fn session(&self) -> &str;
    pub fn snapshot(&self) -> TabSnapshot;                       // sans attente
    pub fn subscribe(&self) -> watch::Receiver<TabSnapshot>;     // changed().await
    pub fn send(&self, input: PreviewInput) -> Result<(), InputRefusal>;
    pub fn decide(&self, id: u64, decision: Decision) -> Result<Option<ExternalOpen>, InputRefusal>;
    pub fn resume(&self) -> Result<(), InputRefusal>;
    pub fn server_lost(&self) -> Result<(), InputRefusal>;       // signal d'US22 : fige l'image
    pub async fn close(self);                                    // bornée : 5 s pour déposer, 5 s pour finir
}
```

### Entrées

```rust
pub struct Viewport { pub width: u32, pub height: u32, pub scale_percent: u16 } // Viewport::clamped(w, h, s)
pub enum PreviewInput {
    Click { x: f32, y: f32, button: PointerButton, count: u8, modifiers: Modifiers },
    Move { x: f32, y: f32 },
    Scroll { x: f32, y: f32, dx: f32, dy: f32 },
    Text(String),                      // texte validé (saisie, IME terminée)
    Key { key: Key, modifiers: Modifiers },
    Resize(Viewport),                  // admis même figé, appliqué à la reprise
    Foreground(bool),                  // premier plan : flux d'images actif ou suspendu
    Navigate(String), Back, Forward, Reload,
}
pub enum Key { Enter, Tab, Backspace, Delete, Escape, ArrowLeft, ArrowRight, ArrowUp, ArrowDown, Home, End, PageUp, PageDown, Space, Char(char) }
pub enum Decision { Stay, OpenExternally }
```

Les coordonnées sont en pixels CSS de la surface, de `0` à `viewport.width` et de `0` à `viewport.height`.

### État publié

```rust
pub struct TabSnapshot {
    pub session: String, pub tab: TabId, pub generation: Generation,
    pub origin: String, pub link_mode: LinkMode, pub url: String,
    pub status: PreviewStatus,          // Starting | Loading | Live | Blocked | Frozen(FreezeReason) | Closed
    pub viewport: Viewport, pub focus: FocusInfo, // foreground, editable, element
    pub can_go_back: bool, pub can_go_forward: bool,
    pub pending: Option<PendingNavigation>, // id, url, origin, cause
    pub frame: Option<PreviewFrame>,        // tab, generation, width, height, png: Arc<[u8]>
    pub frame_is_stale: bool,               // autre génération, relance, figé ou fermé
    pub dropped_frames: u64,
    pub refusal: Option<InputRefusal>, pub engine_error: Option<String>,
}
pub enum FreezeReason { EngineStopped, RendererCrashed, ServerUnreachable(String), StartFailed(String) }
pub enum NavigationCause { Typed, Link, Redirect, NewWindow, Unexpected }
```

Tous les libellés existent en anglais puis en français via `tr` et `tr_format` : `PreviewStatus::label`, `FreezeReason::text`, `NavigationCause::text`, `InputRefusal::text`, `UnavailableReason::text`, `OpenRefusal::text` et `ExternalOpen::label`.

### Refus

- `OpenRefusal` : `Unavailable { reason, external }` (moteur absent, refusé, incompatible ou système non pris en charge, avec l’ouverture externe identifiée), `OtherSession`, `StaleLink`, `NotLocal`, `TooManyTabs`, `Profile`.
- `InputRefusal` : `Starting`, `Frozen`, `DecisionPending`, `Closed`, `Busy` (file pleine), `TooLong`, `InvalidText`, `OutOfBounds`, `NoHistory`, `NotFrozen` (pas de seconde reprise), `StaleDecision` (pas de seconde décision).

### Moteur injectable

```rust
#[async_trait] pub trait RenderEngine: Send + Sync {
    fn capabilities(&self) -> EngineCapabilities; // isolated_profile, keyboard, navigation_guard, png_frames, element_selection
    async fn launch(&self, spec: LaunchSpec) -> Result<Box<dyn RenderProcess>, String>;
}
#[async_trait] pub trait RenderProcess: Send {
    fn send(&mut self, command: EngineCommand) -> Result<(), String>;   // sans attente
    async fn next_event(&mut self) -> Option<EngineEvent>;             // None : processus disparu ; annulable
    async fn shutdown(self: Box<Self>);                                // ce processus et ses descendants seulement
}
pub struct LaunchSpec { pub session: String, pub tab: TabId, pub profile: PathBuf, pub viewport: Viewport }
```

`EngineCommand` et `EngineEvent` forment le vocabulaire commun au double et au moteur réel. `TabState` est la logique pure d’un onglet. Elle est testable seule : `input`, `event`, `decide`, `resume`, `engine_lost`, `server_lost` et `snapshot`.

Sans profil isolé, saisie au clavier, garde de navigation ou images PNG (`EngineCapabilities::missing`), `open` ne propose que le parcours externe.

### Moteur réel (Mac)

```rust
pub fn launch::engine_from_host(path: Option<&Path>, forbidden_roots: &[PathBuf]) -> Result<Arc<dyn RenderEngine>, UnavailableReason>;
pub fn launch::TrustedExecutable::validate(path: &Path, forbidden_roots: &[PathBuf]) -> Result<TrustedExecutable, UnavailableReason>;
pub fn launch::launch_plan(exe: &TrustedExecutable, profile: &Path, viewport: Viewport) -> LaunchPlan;
pub fn launch::create_profile(base: &Path, session: &str, tab: TabId) -> io::Result<PathBuf>;
pub fn launch::remove_profile(base: &Path, profile: &Path) -> io::Result<()>;
pub mod cdp; // CdpCodec, Framer, pump, key_events, FOCUS_EXPRESSION
```

## Prérequis

- macOS. Ailleurs, `engine_from_host` rend `UnsupportedPlatform` et seul le parcours externe est proposé.
- Un exécutable `chrome-headless-shell` déjà présent sur la machine, que l’hôte fournit explicitement. Il ne vient jamais du dépôt, d’une variable d’environnement ni d’un texte de la session. Rien n’est installé ni téléchargé.
- Contrôles de `TrustedExecutable::validate`, sans exécution :
  - chemin absolu, résolu (`canonicalize`), nommé exactement `chrome-headless-shell` ;
  - fichier ordinaire exécutable, non modifiable par le groupe ou les autres ;
  - propriétaire : l’utilisateur ou root ;
  - dossier parent non modifiable par tous ;
  - hors des racines interdites passées par l’hôte (dépôt, worktrees, dossiers de session).
- Un dossier `profiles` dédié, choisi par l’hôte (par exemple sous le cache d’inser). Ce n’est jamais un profil de navigateur de l’utilisateur.

## Protocole

- Transport : `--remote-debugging-pipe`. Deux tubes anonymes créés par inser deviennent les descripteurs 3 (commandes vers le moteur) et 4 (réponses). Chaque message JSON se termine par un octet nul. Aucun port n’est ouvert, aucun autre client ne peut se connecter, il n’y a aucun serveur d’automatisation réseau. Les autres descripteurs sont fermés à l’`exec` ; l’entrée et les sorties standard pointent vers `/dev/null` (aucun journal).
- Démarrage (`CdpCodec::start`) :
  1. `Browser.setDownloadBehavior{deny}`, `Target.setDiscoverTargets`, `Target.createTarget{about:blank}`.
  2. `Target.attachToTarget{flatten}`.
  3. Sur la session de la cible : `Page.enable`, `Fetch.enable` (motif `Document` à l’étape `Request` : la garde), `Emulation.setDeviceMetricsOverride`, `Emulation.setFocusEmulationEnabled` et `Page.setInterceptFileChooserDialog` (aucun fichier proposé).
  4. `Ready` n’est émis qu’après le succès de toutes ces étapes. Un refus donne `StartFailed`, et l’onglet reste figé avec une reprise explicite. Les capacités annoncées sont ainsi démontrées à chaque lancement.
- Garde : chaque `Fetch.requestPaused` devient `NavigationRequest`. Le cadre principal est reconnu quand `frameId` vaut l’identifiant de la cible, une redirection par la présence de `redirectedRequestId`. Une requête admise est poursuivie (`Fetch.continueRequest`). Une requête étrangère du cadre principal reste suspendue jusqu’à la décision, puis `Fetch.failRequest{Aborted}`, qui laisse la page courante en place. Un sous-cadre étranger est abandonné sans décision.
- Images : `Page.startScreencast{png, maxWidth, maxHeight}` au premier plan, `Page.stopScreencast` en arrière-plan. Chaque image est décodée du base64, bornée, vérifiée (signature et en-tête PNG, dimensions) puis acquittée (`screencastFrameAck`). Le moteur n’envoie pas l’image suivante avant l’acquittement : au plus une image est en vol.
- Interactions : `Input.dispatchMouseEvent` (appui et relâchement, déplacement, molette), `Input.insertText`, `Input.dispatchKeyEvent` (codes virtuels, modificateurs Alt 1, Ctrl 2, Meta 4, Maj 8, commandes `selectAll`, `undo` et `redo` du Mac). Historique par `Page.getNavigationHistory` puis `Page.navigateToHistoryEntry`.
- Focus : une expression constante et en lecture seule (`cdp::FOCUS_EXPRESSION`) rend le nom court de l’élément focalisé et indique s’il accepte la saisie. Elle est demandée après un clic, `Tab` et le chargement.
- Boîtes de dialogue JavaScript : refusées (`handleJavaScriptDialog{accept:false}`). Nouvelle fenêtre ouverte par la page : fermée (`Target.closeTarget`), puis décision demandée.
- Bornes : message reçu ≤ `MAX_MESSAGE_BYTES` (environ 10,7 Mo), image ≤ 8 Mo, côté ≤ 4096 px CSS, échelle ≤ 300 %, texte ≤ 2048 caractères, adresse ≤ 2048 octets, 64 entrées en file par onglet, 512 réponses attendues au plus, 4 onglets par session et 12 au total, démarrage en 15 s au plus.

### Options de lancement

`launch_plan` passe ces options :

- `--remote-debugging-pipe` et `--user-data-dir=<profil de l’onglet>` ;
- `--no-first-run`, `--no-default-browser-check`, `--disable-background-networking`, `--disable-component-update`, `--disable-default-apps`, `--disable-extensions`, `--disable-sync`, `--disable-breakpad`, `--mute-audio` ;
- `--use-mock-keychain` et `--password-store=basic`, pour ne toucher ni au trousseau ni au gestionnaire de mots de passe ;
- `--deny-permission-prompts` ;
- `--window-size`, puis `about:blank`.

L’environnement est vidé. Il ne reste que `HOME` et `TMPDIR` (tous deux dans le profil) et `PATH=/usr/bin:/bin`. Aucune option de `FORBIDDEN_FLAGS` n’est jamais passée :

- protections du moteur : `--no-sandbox`, `--disable-web-security`, `--disable-site-isolation-trials`, `--allow-running-insecure-content`, `--ignore-certificate-errors` ;
- accès réseau au moteur : `--remote-debugging-port`, `--remote-debugging-address`, `--remote-allow-origins` ;
- autres : `--load-extension`, `--proxy-server` (sauf vers le relais inexistant de l’onglet de l’agent), `--profile-directory`, `--single-process`, `--no-zygote`, et les options qui désactivent un bac à sable.

Aucun cookie, jeton ni environnement personnel n’est transmis.

## Cycle d’isolement

1. `open` revérifie le lien (session, fraîcheur, boucle locale, origine), puis la disponibilité et les capacités du moteur. Il réserve un `TabId` dans les limites. En cas de refus, rien n’est créé.
2. `leased_profile` crée `profiles/s-<empreinte SHA-256 de la session>/t<onglet>-<pid>-<nonce>/` en 0700. Le dossier doit être neuf. Il contient le témoin `.inser-preview-profile` et `tmp/`, et un nom de session hostile ne sort pas de la base.
3. Le lancement se fait avec ce profil. Le processus est chef de son propre groupe (`process_group(0)`) et son arrêt est automatique si sa poignée est lâchée (`kill_on_drop`).
4. Après `Ready`, l’onglet envoie sa taille et son premier plan, puis navigue vers l’adresse admise.
5. Perte du processus : l’état passe à `Frozen(EngineStopped)` et l’image reste, signalée. `resume` relance un processus pour ce seul onglet, avec le même profil : cookies et stockage de la session survivent à la reprise. L’onglet revient ensuite à la dernière adresse admise, avec une nouvelle génération. Une seconde reprise est refusée.
6. Perte du serveur (`LoadFailed`, page d’erreur du moteur, ou `server_lost` signalé par US22) : l’état passe à `Frozen(ServerUnreachable)` sans relance du moteur. `resume` recharge la dernière adresse admise. Le serveur n’est jamais touché.
7. Fermeture (`close` ou lâcher la poignée) :
   - `Browser.close`, puis 3 s d’attente ;
   - si le processus n’est pas encore récolté, `killpg` de son propre groupe : son numéro ne peut pas avoir été réutilisé. Puis récolte ;
   - suppression du profil, seulement sous la base et avec son témoin. Le dossier de session vide est retiré ;
   - libération du `TabId`.

   Les autres onglets, les autres sessions et le serveur de développement ne sont jamais visés. L’API n’accepte aucun numéro de processus.

## Coût et distribution

Sur le Mac arm64 de recette, la distribution locale déjà présente occupe environ
206 Mio sur disque, dont 171 Mio pour l’exécutable. Un processus principal et
ses sous-processus sont réservés par onglet. La mémoire résidente dépend de la
page et n’a pas été mesurée. La dernière image de chaque onglet et la file de
messages sont bornées. Deux sessions sur des pages HTTP locales, deux envois
de formulaires, la navigation et la reprise ont pris environ 1,5 s dans
l’essai dédié. Ce chiffre inclut les délais de stabilisation des images.

Inser n’installe ni ne télécharge de navigateur. L’hôte de bureau choisit un
binaire local de confiance. La configuration du projet ne peut pas le désigner.
Sans moteur compatible, seule l’ouverture externe explicite reste disponible.
Une distribution groupée demanderait les notices de Chromium, la signature,
la notarisation et une maintenance des mises à jour.

## Limites et risques restants

1. **Portée du contrôle.** L’essai réel arm64 vérifie l’échange d’images, les
   formulaires, le focus, le défilement, l’historique, la réponse à une
   redirection HTTP entre deux origines locales et la fermeture. Le rejet de
   la redirection conserve le document et son dernier rendu. Les deux serveurs
   restent accessibles. La perte du serveur est injectée par le pilote.
   L’essai ne qualifie pas les autres versions du navigateur.
2. **Nouvelle fenêtre.** La garde (`Fetch`) n’est active que sur la cible de l’onglet. Une fenêtre ouverte par la page est fermée dès `Target.targetCreated`, mais sa première requête peut partir avant, vers ce Mac seulement tant que l’onglet n’a pas reçu l’accord décrit plus bas.
3. **Autres programmes de ce Mac.** Sans accord, la page de ton onglet peut joindre tout port de la boucle locale, pas seulement les serveurs de la session. Elle ne lit leur réponse que s’ils l’autorisent (règles du navigateur).
4. **Validation inattendue.** Un document étranger validé sans requête interceptée n’est jamais montré : l’image est mise en quarantaine, une décision est demandée, puis l’onglet revient à l’adresse admise. La requête est toutefois déjà partie.
5. **Image en vol.** L’onglet écarte les images antérieures au chargement du
   document. Le protocole ne porte pas de génération pour identifier une
   image particulièrement tardive après le démarrage du nouveau flux.
6. **Focus.** L’expression s’exécute dans la page. Une page peut fausser ce résultat, qui n’est qu’une indication d’affichage.
7. **HTTPS local avec certificat non reconnu.** Refusé, sans contournement : l’image se fige (`ServerUnreachable`) et le parcours externe reste disponible.
8. **Clavier.** Pas de composition IME en cours (seul le texte validé passe par `Text`). Pas de copier-coller, puisque le presse-papiers est exclu. Seuls `selectAll`, `undo` et `redo` sont associés parmi les raccourcis du Mac.
9. **Profils orphelins.** L’hôte libère les profils quand les onglets ferment.
   Au démarrage, il examine seulement son dossier dédié. Il ignore les liens,
   les témoins non conformes, les onglets encore verrouillés et les profils
   créés depuis moins d’une heure.
10. **Verrous après plantage.** Avec un profil réutilisé, `SingletonLock` peut rester. Le comportement est à vérifier en recette.
11. **Course au `fork`.** macOS n’a pas `pipe2`. Entre `pipe` et `FD_CLOEXEC`, un autre fil qui lance un processus pourrait hériter d’un bout de tube : le moteur ne verrait alors pas la fermeture. Il n’y a pas d’élévation d’accès.
12. **Perte du serveur.** Pendant la consultation, elle n’est détectée qu’à la navigation suivante ou par `server_lost`, que la vue doit appeler à partir du relevé US22.
13. **US24 non implémentée.** `EngineCapabilities::element_selection` vaut `false`. L’extension prévue ajoutera une entrée de sélection née d’un geste de l’utilisateur dans la surface, qualifiée par la génération courante et revérifiée avant et après acquisition, avec un événement de résultat sans cookies ni corps de requête.

## Consommation par l’étape UI (T117) et l’assemblage

- Créer `PreviewHost` une fois, avec `engine_from_host(chemin configuré, racines interdites)` et un dossier de profils dédié. Appeler `open` sur le runtime de `Core` au clic de la fiche, après `verify_server` ou `verify_manual`.
- Afficher `snapshot().frame` avec `gpui::Image::from_bytes(ImageFormat::Png, frame.png.to_vec())`, mis en cache par `(tab, generation, pointeur de png)`. Superposer « image figée » quand `frame_is_stale`, `status.label()` et le bouton de reprise (`resume`).
- Ramener les coordonnées GPUI aux pixels CSS de `viewport`. Envoyer `Resize` (avec anti-rebond) au changement de taille et `Foreground` au changement d’onglet. Envoyer `Text` pour la saisie validée et `Key` pour les touches.
- Si `pending` est présent, afficher la cause (`cause.text()`), l’origine et deux actions : rester, ou `ExternalOpen::label()`. Ouvrir l’URL rendue par `decide` avec l’ouverture externe existante, une seule fois.
- Sur `OpenRefusal::Unavailable`, proposer seulement `external`, identifiée comme externe.
## Tests

Exécuter `cargo test --locked --offline -p inser-core --lib backend::preview`
pour le contrat hors ligne. Le test facultatif
`backend::preview::recette::us23_deux_pages_locales_et_deux_profils` utilise
deux serveurs HTTP éphémères et deux profils jetables. Sur un Mac dédié,
fournir le chemin absolu du binaire de recette dans `INSER_TEST_CHROME`,
puis sélectionner ce test avec `-- --ignored --exact`. La variable
`INSER_PREVIEW_PROOF` désigne éventuellement un dossier vide pour les PNG.
Ces deux variables ne sont lues que dans le test.

- `preview/tests.rs` (contrat et hôte, double `FakeEngine`) :
  - origine stricte ;
  - refus d’une autre session, d’un lien périmé ou d’un hôte distant ;
  - démarrage ;
  - images d’une navigation antérieure écartées ;
  - requêtes admises et sous-cadres ;
  - suspension et décision, sans double effet ;
  - redirection, adresse saisie, nouvelle fenêtre ;
  - validation inattendue ;
  - bornes des entrées ;
  - images invalides ;
  - perte du moteur puis reprise unique ;
  - perte du serveur et rechargement ;
  - libellés EN et FR ;
  - deux sessions séparées (profils, saisies, tailles, fermeture de A sans effet sur B) ;
  - reprise dans le même onglet et le même profil ;
  - moteur absent ou incompatible, avec repli externe et aucun profil créé ;
  - limite d’onglets ;
  - échec de démarrage puis reprise.
- `preview/tests_engine.rs` (moteur réel sans exécution) :
  - découpage par octet nul et taille maximale ;
  - séquence de démarrage et garde ;
  - requêtes suspendues ;
  - images et acquittement ;
  - historique et échecs ;
  - nouvelles fenêtres, dialogues, plantage, détachement ;
  - souris, clavier, texte et focus ;
  - pompe sur un tube simulé en mémoire (`tokio::io::duplex`) jusqu’à `Browser.close`, et tube fermé ;
  - exécutable de confiance (fichier inerte jamais exécuté) ;
  - plan de lancement sans option interdite ni environnement hérité ;
  - profils privés par session et onglet, supprimés seulement avec leur témoin.
