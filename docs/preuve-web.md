# Preuve web depuis l’onglet « Aperçu » (US24)

[Récit US24](features/parite-agents/004-environnements/spec.md#us24) · [Contrat](features/parite-agents/004-environnements/contracts/environnements.md#us24) · [Tâches T118 à T121](features/parite-agents/004-environnements/tasks.md#us24) · [Onglet d’aperçu (US23)](onglet-apercu.md) · [Moteur (US23)](apercu-session.md)

Une preuve montre un élément précis d’une page locale consentie, avec une image annotée, un enregistrement court facultatif et les erreurs choisies. Elle devient un ensemble de pièces versionnées du brouillon de la session. Chaque pièce se retire seule avant l’envoi.

Sur Mac, commence par [choisir et enregistrer le moteur d’aperçu](onglet-apercu.md#activer-le-moteur-local). Attends que le profil soit vérifié, puis ouvre l’aperçu depuis le serveur de la session. Sous Bash local, ouvre **Terminal local** à la main si tu en as besoin pour démarrer le serveur. Le dossier de ce terminal doit être confirmé par le même hôte. Comme sous Kernel, **Ajouter au brouillon** ne lance aucun tour.

La preuve s’appuie sur les primitives de l’aperçu US23. Les images PNG du moteur servent à la capture et à l’enregistrement. La sélection d’un élément et les diagnostics exigent des capacités annoncées par le moteur. La vue reste en GPUI, sans webview ni JavaScript côté client.

## Code

| Couche | Fichier | Rôle |
| --- | --- | --- |
| Contrat et filtrage (T120) | `crates/inser-core/src/backend/preview/proof.rs` | expurgation, élément minimal, diagnostics, codec PNG et APNG, masques, prise bornée |
| Onglet (T120) | `crates/inser-core/src/backend/preview.rs` | `PreviewInput::Pick`, `EngineCommand::Pick`, `EngineEvent::{Console, RequestFailed, Picked}`, état publié |
| Parcours (T119) | `crates/inser-agents/src/review/preview/proof.rs` | `WebProof` : sélection, capture, prise, relecture, décalage, choix, destination |
| Store | `crates/inser-agents/src/review/preview.rs` | `PreviewTabs::start_pick`, `start_capture`, `start_record`, `stop_recording`, `pick_at`, `repick`, `update_proof`, `discard_proof` et minuterie |
| Pièces (T118) | `crates/inser-agents/src/compose/attachments/web_proof.rs` | fiche, noms versionnés, `ProofJob`, refus, limites |
| Vue (T121) | `crates/inser-agents-ui/src/review/preview/proof.rs` | bouton, bande d’actions, relecture |
| Brouillon (T121) | `crates/inser-agents-ui/src/thread/attachments.rs` | `attach_proof_files`, `draft_destination`, prise en charge du clip, puces et aperçu |
| Double | `crates/inser-agents/src/review/preview/double.rs` | `FakeControl::set_element`, `emit` pour les diagnostics ; US79 : `set_fields` (relevé envoyé avant chaque image) |
| Champs (US79) | `proof.rs` (`FieldCover`, `CoverageGap`, `FieldBlock`), `preview.rs` (`EngineEvent::Fields`, `TabState::allow_fields`), `cdp.rs` (`FIELDS_EXPRESSION`) | relevé image par image, masques d'office, couverture incertaine, cadres opaques situés |

## Parcours

1. **Entrée.** Le bouton `preview-proof` de la barre déplie une bande flottante en bas de la surface. Cette bande ne modifie pas la taille de la page.
2. **Actions.**
   - « Choisir un élément » n’apparaît que si le moteur annonce `element_selection`.
   - « Capturer la vue » demande une nouvelle capture vérifiée de la page.
   - « Enregistrer (30 s max) » démarre une prise animée.
   - Les capacités absentes sont nommées dans la bande.
3. **Sélection.** Le clic suivant dans la page devient `PreviewInput::Pick`. Il n’atteint jamais la page. Échap annule. La réponse est qualifiée par la génération et la taille du geste :
   - `Found` : élément visible ;
   - `Inaccessible` : rien d’utilisable sous le point ;
   - `Drifted(Navigated | Resized | Stopped)` : la page a changé avant la réponse.
4. **Enregistrement.**
   - Inser demande une capture initiale puis au plus une capture par seconde, avec une seule demande en vol. L’enregistrement à joindre doit contenir au moins deux captures vérifiées du même document et du même repère. Le relevé du flux pour la simple relecture est borné à une image toutes les 100 ms, 300 images et 24 Mio.
   - La prise se termine au plus tard à 30 s, même sans nouvelle image. Elle peut se terminer plus tôt si elle atteint la limite de taille. La minuterie du store tourne toutes les 250 ms.
   - L’arrêt est visible (`preview-proof-stop`) et le temps écoulé est affiché.
   - La saisie au clavier vers la page est refusée pendant la prise (`InputRefusal::Recording`) : aucune frappe n’y est enregistrée.
   - Une navigation, un changement de taille, un arrêt du rendu ou la fermeture rendent la prise incomplète.
5. **Relecture.** Elle s’affiche par-dessus la surface. L’en-tête et les actions restent fixes, le contenu défile.
   - Image finale réellement recomposée : masques remplacés dans les pixels, contours des zones.
   - Outils : « Glisser : annoter une zone » ou « masquer une zone », « Entourer l’élément », « Envoyer seulement autour des zones » (projection minimale, marge de 24 px, activée par défaut), annuler la dernière marque.
   - Glissement (U79-A03) : le pointeur est suivi dans toute la fenêtre, y compris hors de l’image, et sa position est bornée à l’image, relâchement dehors compris. L’origine et l’échelle sont celles de la boîte où l’image est dessinée, à l’intérieur de sa bordure. Glisser d’un coin d’un cadre au bord à un point hors de l’image le couvre donc jusqu’au bord, à toute échelle d’affichage ; la règle de couverture du cœur reste stricte, sans tolérance.
   - Cible ou motif de son absence. Un décalage détecté après la prise (`drift`) est signalé avec « Refaire la sélection » et « Garder uniquement la capture ».
   - La relecture montre l’état, la durée et les images de l’enregistrement. Les flèches permettent de choisir une image fixe parmi les captures vérifiées. Une prise issue du seul flux est consultable sans possibilité de joindre ses images.
   - Champs de saisie (US79) : masqués d’office dans l’image relue comme dans l’envoi ; la ligne `preview-proof-fields` dit combien de zones sont masquées, ou pourquoi la couverture d’une pièce qui partirait est incertaine et que l’ajout est bloqué ; un cadre opaque à masquer est entouré (voir « Champs masqués d’office »).
   - Erreurs : aucune n’est cochée d’office. La note rappelle que ni en-tête, ni cookie, ni corps n’est envoyé.
   - Choisis les pièces à ajouter au brouillon. **Enregistrement** est décoché par défaut, même après une prise complète.
   - Le champ de consigne accepte plusieurs paragraphes. Entrée ajoute une ligne et n’agit pas sur la page. Pour garder la consigne, laisse « Fiche » cochée. Sinon, efface-la avant d’ajouter l’image seule.
   - La relecture montre le texte exact de la fiche, y compris les valeurs masquées dans la consigne.
6. **Ajout.** « Ajouter au brouillon » vérifie la preuve (`WebProof::prepare_for_draft`, dont la couverture des champs), prépare les pièces hors du fil de l’interface, puis les ajoute au brouillon exact. Les refus sont affichés dans la relecture, rien n’est écrit. Après l’ajout, la preuve est refermée et ses images libérées.

## Contrat de données

### Filtrage avant toute conservation (`inser-core`)

- **Adresse** (`redact_url`) : identifiants, fragment et valeurs de paramètres retirés (`clé=***`). Les segments de chemin d’allure de jeton (20 caractères ou plus, lettres et chiffres) sont masqués. Les schémas `data:`, `blob:` et analogues sont réduits à `schéma:***`. Longueur bornée à 512.
- **Texte de la page** (`redact_text`) : contrôles retirés, adresses incluses expurgées, longueur bornée (300 pour un diagnostic, 64 pour un nom).
- **Élément** (`PickedElement`) : balise et rôle (`[a-z0-9-]`, 32 au plus), nom court et rectangle visible borné à la page. Le nom d’un champ (`input`, `textarea`, `select`, `textbox`…) n’est jamais retenu.
- **Diagnostics** :
  - console limitée aux niveaux `Error` et `Warning` ;
  - requêtes en échec seulement (statut 400 ou plus, ou motif d’échec), avec méthode, adresse expurgée, statut et motif ;
  - le vocabulaire du moteur ne porte ni en-tête, ni cookie, ni corps ;
  - 50 diagnostics au plus, écartés à la validation d’une autre navigation.
- **Images** : décodage PNG 8 bits RVB ou RVBA non entrelacé, avec vérification des sommes de contrôle et 16 Mpx au plus. Masques, zones et recadrage sont appliqués avant tout encodage.

### Pièces versionnées (`compose::attachments::web_proof`)

| Pièce | Nom | Contenu |
| --- | --- | --- |
| Fiche | `web-proof-<n>.md` | texte stable en anglais, passé par le masquage des extraits US07 |
| Image | `web-proof-<n>.png` | image finale masquée, annotée, éventuellement projetée |
| Enregistrement | `web-proof-<n>-clip-<s>s.png` | APNG finalisé, chaque image masquée et recadrée comme l’image fixe ; seulement si la destination l’admet |

- `n` suit les pièces déjà présentes dans le brouillon (`next_proof_version`), y compris après une relance.
- La fiche ne cite aucun fichier. Retirer l’image ou l’enregistrement ne laisse donc aucune trace dans l’envoi.

La consigne facultative est propre à la preuve ouverte. Le modèle partagé ne reçoit que sa version filtrée. Une consigne non vide figure dans la section `## Requested change` de la fiche, en texte littéral indenté. La limite des extraits de 32 Kio s’applique aussi à cette consigne. L’ajout refuse une consigne trop longue ou sans fiche. La fermeture de la preuve ne prépare aucune autre consigne.

Champs de la fiche :

- format `inser.web-proof/1` ;
- origine et page expurgée ;
- page en pixels CSS et échelle ;
- instant (ISO 8601 UTC) ;
- taille de la capture et zone envoyée ;
- élément ou motif de son absence ;
- zones en pixels de l’image envoyée ;
- nombre de masques ;
- erreurs choisies avec leur instant ;
- rappel de ce qui n’est jamais inclus.

### Destination et refus

La preuve retient la machine, le profil du harness, le fil et la génération du brouillon (`Destination` US25). Au moment de l’ajout, `attach_proof_files` revérifie cette destination, la disponibilité des noms de pièces et les limites du message, pièces déjà jointes comprises (20 fichiers, 64 Mio).

Kernel et les versions de Bash qui acceptent des fichiers peuvent recevoir les pièces. Un hôte Bash limité au texte refuse tout le lot, y compris la fiche Markdown. Dans ce cas, le brouillon reste intact.

Motifs (`ProofRefusal`) :

- `NotReady`, `NoCapture`, `NothingChosen` ;
- `DestinationChanged` : bouton « Ajouter au brouillon actuel de la session » ;
- `Drifted` : refaire la sélection ou garder la capture ;
- `ClipIncomplete` : jamais ajoutée d’office ;
- `ClipRefused` demande de retirer l’enregistrement avant de réessayer avec les autres pièces compatibles.
- `Image`, `Limit`, `TextOnly` ;
- US79 : `Image(ImageRefusal::FieldsUncovered)` : des champs ne sont pas tous situés dans une pièce qui partirait, sans qu’un masque puisse y suppléer ; `Image(ImageRefusal::FrameUnmasked)` (U79-A02) : un cadre opaque situé est visible dans la zone envoyée sans être entièrement masqué à la main.

### Enregistrement en pièce jointe

Relis les images à l’aide des flèches. Si la prise est complète et vérifiée, coche **Enregistrement**, puis choisis **Ajouter au brouillon**. L’animation est un fichier PNG animé (APNG) distinct de la fiche Markdown et du PNG fixe. L’aperçu de la pièce montre sa première image. Tu peux retirer chaque pièce séparément avant d’envoyer ton message.

`proof_media_support_for` vérifie le fil, la correspondance avec l’hôte lancé localement, la connexion au protocole RPC 4 et les droits d’écriture. Bash doit aussi annoncer qu’il accepte des fichiers. Une intégration peut encore interdire l’enregistrement par `set_proof_media_support`.

Les deux hôtes traitent l’APNG comme un fichier local. La présence de cette pièce ne prouve pas que le modèle peut examiner les images ou interpréter leur mouvement. Certains outils n’en lisent que la première image. Un modèle peut également répondre à partir de la seule fiche.

Le contrôle se répète après l’encodage asynchrone. Un changement de profil, de fil ou de génération du brouillon interdit l’ajout au nouveau destinataire. Une perte de la connexion empêche le dépôt de tout le lot contenant l’enregistrement.

### Reprise

La preuve est liée à l’onglet (`TabId`) et à sa génération. Elle est libérée avec l’onglet (`close`, `reconcile`).

- **Arrêt du moteur puis reprise** : la nouvelle navigation est signalée par `Navigated`.
- **Hôte remplacé ou réouverture** :
  - un enregistrement devient incomplet (`ClipEnd::Closed`) ;
  - une sélection sans image est abandonnée ;
  - une relecture signale `Stopped`.
- **Relance d’Inser** : rien n’est persisté. Seules les pièces déjà ajoutées subsistent dans le brouillon.

## Capacités du moteur

| Capacité | Double (`FakeEngine`) | Moteur réel du Mac (`chrome-headless-shell`) |
| --- | --- | --- |
| Capture, enregistrement (images PNG) | oui | oui (images d’US23, démontrées à chaque lancement) |
| Sélection d’élément (`element_selection`) | sur demande (`with_proof`) | annoncée, **ouverte après démonstration** par chaque processus |
| Console et réseau (`diagnostics`) | sur demande (`with_proof`) | annoncés, **ouverts après démonstration** par chaque processus |

### Moteur réel : démonstration au lancement

Code : `crates/inser-core/src/backend/preview/cdp.rs` (traduction), `chrome.rs` (annonce), `driver.rs` et `preview.rs` (ouverture dans l’onglet). Le protocole reste celui d’US23 : tubes privés, aucun port, aucune option de lancement ni origine ajoutée.

- **Annonce.** `ChromeEngine::capabilities()` rend `full(…).with_proof(true, true).checked_at_launch()`. `proof_checked_at_launch` impose à l’onglet (`TabState::require_proof_check`) de garder les deux capacités fermées tant que le processus courant ne les a pas démontrées.
- **Sondes** (`cdp::PROOF_PROBES`). Elles partent seulement après `Ready`, donc une fois la garde de navigation active, et avant la première navigation demandée par l’onglet :
  1. `DOM.getNodeForLocation { x: 0, y: 0 }`, `DOM.describeNode`, `DOM.getBoxModel`, `Accessibility.getPartialAXTree` avec un identifiant de nœud invalide, sur la page vierge du moteur. Une méthode est présente si le moteur ne répond pas `-32601` (méthode inconnue).
  2. `Runtime.enable` et `Network.enable { maxTotalBufferSize: 0, maxResourceBufferSize: 0, maxPostDataSize: 0 }` doivent réussir.
  3. US79 : `Page.createIsolatedWorld { frameId, worldName: "inser-fields", grantUniveralAccess: false }` doit réussir. Sinon les images partent sans relevé des champs et leur couverture reste incertaine. Les deux autres capacités n’en dépendent pas et ne l’attendent pas : elles sont annoncées dès les six premières réponses (U79-A02).
- **Ouverture.** Les réponses produisent une seule fois `EngineEvent::ProofCapabilities { element_selection, diagnostics }`. La sélection exige les trois méthodes DOM. L’arbre d’accessibilité est facultatif : sans lui, l’élément n’a ni rôle ni nom. Les diagnostics exigent les deux domaines. L’onglet ne s’ouvre jamais au-delà de l’annonce.
- **Fermeture.** Perte du moteur, échec de démarrage et relance referment les capacités jusqu’à la démonstration suivante. Une sélection en cours se termine alors sans cible.
- **État publié.** `TabSnapshot::element_selection` et `TabSnapshot::diagnostics_available` disent ce qui est possible maintenant dans l’onglet. Une sélection demandée avant la démonstration est refusée (`InputRefusal::Unsupported`) et n’atteint pas le moteur.

### Moteur réel : sélection d’un élément

`EngineCommand::Pick { id, x, y }` devient, sans aucun script de la page et sur le seul identifiant de nœud :

1. `DOM.getNodeForLocation { x, y, includeUserAgentShadowDOM: false, ignorePointerEventsNone: false }` (pixels CSS entiers). Le nœud doit appartenir au cadre principal (`frameId` égal à la cible de l’onglet).
2. `DOM.describeNode { backendNodeId, depth: 0 }`. Seuls `nodeType`, `localName` et `pseudoType` sont lus, jamais les attributs ni le texte. Écartés : autre nœud qu’un élément, pseudo-élément, `html`, `body`, porteurs d’un autre document (`iframe`, `frame`, `frameset`, `object`, `embed`, `fencedframe`).
3. `Accessibility.getPartialAXTree { backendNodeId, fetchRelatives: false }`. Seuls `role.value` et `name.value` du nœud demandé sont lus, jamais `value`. Le nom est omis :
   - pour un champ (rôles `textbox`, `searchbox`, `combobox`, `spinbutton`, `slider`, `listbox`) ;
   - pour un élément modifiable (propriété `editable`, `settable` ou `valuetext`) ;
   - s’il est d’allure privée : `@`, six chiffres consécutifs ou plus, mot de 20 caractères ou plus mêlant lettres et chiffres.
   Un nœud ignoré n’a ni rôle ni nom. Une erreur de cette étape laisse l’élément sans rôle ni nom.
4. `DOM.getBoxModel { backendNodeId }`. Le rectangle englobant du contour doit encore couvrir le point choisi, à 1 px près. Sinon l’élément a bougé.
5. `EngineEvent::Picked { id, element }`, puis filtrage par `PickedElement::filter` dans l’onglet.

Une sélection se termine par `element: None`, sans inventer de cible et en nettoyant ses étapes attendues (une réponse tardive est ignorée) :

- capacité non démontrée, page en chargement, navigation en cours ou en attente de décision, point hors de la page ;
- réponse d’erreur, sous-cadre, nœud disparu, élément écarté ou déplacé ;
- pendant la sélection : nouveau document, ancre, rechargement, retour, requête de document principale, plantage, changement de taille, nouvelle sélection ;
- délai : `cdp::PICK_TIMEOUT` (3 s), mesuré par la pompe.

L’onglet qualifie ensuite la réponse : `Drifted(Navigated | Resized | Stopped)` si sa génération, sa taille ou son état ont changé, sinon `Inaccessible`. Une seule sélection est en cours par onglet : au plus une requête attendue.

### Moteur réel : console et réseau

Seuls les événements portant la session de l’onglet (`sessionId`) sont lus. Un autre onglet, une autre cible ou le navigateur ne fournissent jamais de diagnostic.

- **Console.** `Runtime.consoleAPICalled` de type `error` ou `warning`, et `Runtime.exceptionThrown`.
  - Seuls les contextes par défaut du cadre principal sont acceptés, suivis par `Runtime.executionContextCreated`, `…Destroyed` et `…sCleared` (16 au plus).
  - Texte : chaînes (première ligne), nombres, booléens et `null`. D’un objet d’erreur, seule la première ligne de sa description est gardée. Tout autre objet devient `[object]`, `[function]`…, sans aperçu de ses propriétés.
  - 8 arguments et 1 024 caractères au plus, puis l’onglet expurge et borne à 300.
  - L’instant est celui du moteur (ms Unix). Un instant douteux écarte le message.
- **Réseau.** Requêtes du seul cadre principal, reliées par `requestId` (256 suivies au plus ; au-delà, ignorées).
  - `Network.requestWillBeSent` fournit la méthode, l’adresse (2 048 caractères au plus), le chargeur et l’instant de départ.
  - `Network.responseReceived` d’un statut de 400 ou plus, ou `Network.loadingFailed` avec son `errorText` (120 caractères), produisent `EngineEvent::RequestFailed`. L’instant est celui du départ plus la durée mesurée par le moteur.
  - Les annulations et `ERR_ABORTED` (navigation, garde) ne sont pas des erreurs de la page.
  - `Network.loadingFinished` et toute issue retirent la requête suivie.
  - Une issue d’identifiant inconnu n’est jamais attribuée.
- **Rattachement à la navigation.**
  - Pendant une navigation du cadre principal (commande de navigation, requête de document suspendue par la garde), rien de l’ancien document n’est attribué. Seule la requête de document de la navigation elle-même l’est.
  - À la validation (`Page.frameNavigated`), seules les requêtes du nouveau chargeur restent suivies.
  - Un refus de la garde (`Fail`) ou un arrêt sans nouveau document (`Page.frameStoppedLoading`) rend la parole au document courant.
- **Jamais lus ni conservés.** En-têtes, cookies, corps de requête et de réponse, `postData`, événements `requestWillBeSentExtraInfo` et `responseReceivedExtraInfo`, `getResponseBody`, `getRequestPostData`, attributs et texte des nœuds. Ces champs peuvent traverser le tube dans un message du moteur, mais aucun n’est extrait. Le moteur ne garde aucun corps (`maxTotalBufferSize: 0`).
- **Non activé.** `Log.enable`, prévu au départ, n’est pas activé. Ses entrées ne désignent ni cadre ni contexte : elles ne pourraient pas être attribuées sans risque à la page.

### Essai de l’API du pilote (coordinateur)

Les étapes ci-dessous sont automatisées par l’essai opt-in `backend::preview::recette::us24_selection_et_diagnostics_du_meme_onglet` (`cargo test --offline --locked -p inser-core --lib backend::preview::recette::us24 -- --ignored --exact`), à lancer dans un profil éphémère avec le `chrome-headless-shell` de recette. Il sert une page de démonstration synthétique en boucle locale, dans un onglet neuf sans compte. Le navigateur personnel n’est jamais utilisé.

1. **Page témoin.** Un bouton `Save` en position absolue, un champ `token` prérempli, une `iframe` de même origine, un appel `fetch('/api/save?session=demo-secret')` auquel le serveur répond 500, un `fetch('/api/other')` vers un port fermé, et `console.error('Save failed')`.
2. **Moteur.** `launch::engine_from_host(Some(&chrome_headless_shell_de_recette), &[dossier_du_projet])`, puis `PreviewHost::new(Ok(engine), dossier_temporaire_neuf)`. Ouvrir la page par `host.open(OpenRequest { … })` avec un `VerifiedLink` de la page.
3. **Démonstration.** Attendre `status == Live`, puis `snapshot.element_selection && snapshot.diagnostics_available`. Si l’une reste fausse, noter la sonde en cause : l’indisponibilité doit rester affichée telle quelle, la capture seule reste possible.
4. **Sélection.**
   - `tab.send(PreviewInput::Pick { x, y })` au centre du bouton : `snapshot.pick.outcome == Found` avec `button`, rôle `button`, nom `Save` et le rectangle attendu en pixels CSS.
   - Sur le champ : `input`, rôle `textbox`, **sans nom**.
   - Sur l’`iframe`, dans le vide ou sur `body` : `Inaccessible`.
   - Pendant une sélection, `PreviewInput::Resize` donne `Drifted(Resized)` et `PreviewInput::Reload` donne `Drifted(Navigated)`.
5. **Diagnostics.** `snapshot.diagnostics` doit contenir `request GET http://127.0.0.1:<port>/api/save?session=*** -> 500`, l’échec de transport de `/api/other` et `console error: Save failed`. Recharger : les erreurs de l’ancien document disparaissent à la validation du nouveau.
6. **Absences.** Ni cookie, ni en-tête, ni corps, ni valeur du champ `token` dans `snapshot.diagnostics`, `snapshot.pick` ou les pièces jointes produites. Aucune requête vers une autre origine.
7. **Reprise.** Arrêter le processus de l’onglet : `element_selection == false`, sélection en cours terminée en `Drifted(Stopped)`. Après `tab.resume()`, les capacités ne reviennent qu’après une nouvelle démonstration.
8. **Fermeture.** `tab.close().await` : profil temporaire supprimé, serveur de démonstration intact.

### Tests de contrat du moteur

`crates/inser-core/src/backend/preview/tests_proof_engine.rs` utilise des paquets JSON inventés, un tube en mémoire (`tokio::io::duplex`) et des doubles de processus. Aucun navigateur, processus, réseau ni script n’est lancé.

- sondes après la garde, ouverture unique, méthode absente ou domaine refusé ;
- sélection complète sans script ni attribut, puis cadre étranger, nœud disparu, racine, pseudo-élément, déplacement et boîte illisible ;
- interruption par validation, ancre, rechargement, garde, plantage ou taille, nouvelle sélection, refus pendant un chargement, délai avec réponse tardive ignorée ;
- nom omis pour un champ, un élément modifiable ou une valeur douteuse, arbre d’accessibilité absent ;
- console et exceptions du seul cadre principal, sans aperçu d’objet, autre session ignorée ;
- requêtes corrélées sans en-tête, cookie ni corps, annulations, sous-cadre, identifiant inconnu, redirection, horloge douteuse ;
- ancien document jamais attribué à la navigation suivante, refus de la garde, arrêt sans document ;
- bornes de suivi ;
- onglet et pilote qui n’ouvrent la preuve qu’après démonstration et la referment à chaque relance ;
- pompe qui termine une sélection sans réponse après son délai.

## Champs masqués d’office (US79)

Décision D1 révisée du run des lots 01 à 07 : les rectangles des champs sont relevés et appliqués **image par image**, chaque image par **son** relevé. Quand la couverture d’une pièce qui partirait réellement est incertaine, son ajout est **bloqué**. Un cadre opaque situé peut être levé par un masque à la main qui le couvre ; une incertitude non localisable, seulement par le retrait de la pièce ou une nouvelle capture. Aucune valeur n’est lue : seuls des rectangles le sont.

Ce masquage **réduit** les fuites de l’aperçu ; il ne les ferme pas toutes. Voir « Limites connues » : elles existaient avant US79 et restent ouvertes.

U79-B01 (conception retenue : revue RCONC-R02, section 3) : inser **ne juge plus ce qui est visible**. Chaque boîte de champ qui coupe la vue est masquée, même derrière une superposition ; chaque cadre non inspectable qui coupe la vue est opaque. L’image fixe vient d’une **capture vérifiée** : une image neuve que deux relevés concordants encadrent, sauf quand l’utilisateur choisit une image de la prise (voir « Compromis U79-B01 »). Les compromis sont écrits plus bas (« Compromis U79-B01 », « U79-B02 »).

### Relevé par le moteur réel (`cdp.rs`)

- **Quand.** Pour chaque image du rendu (`Page.screencastFrame`) d’un document chargé, hors navigation, si le monde isolé a été démontré. L’image est **retenue** le temps du relevé. Puis `EngineEvent::Fields { ack }` et `EngineEvent::Frame { ack }` partent ensemble, avec le même `ack`. Le relevé est donc pris **après** son image ; il n’est pas pris au même instant (voir les limites). Deux images au plus sont retenues ; au-delà, la plus ancienne part sans relevé.
- **Comment.** `Runtime.evaluate` de `FIELDS_EXPRESSION` dans le monde isolé `inser-fields` (`Page.createIsolatedWorld`, recréé à chaque document). Le monde isolé protège le script du relevé contre les redéfinitions ordinaires des prototypes par la page. Il ne garantit pas que le DOM partagé, lu après coup, corresponde aux pixels déjà rendus.
- **Parcours.** Le document, les racines fantômes ouvertes et tout document intégré accessible, sur 8 niveaux au plus : `iframe` et `frame` de même origine (`contentDocument`) et, depuis U79-A02, `object` et `embed` dont le document est accessible (`contentDocument`, ou `getSVGDocument()`, par exemple un logo SVG de même origine). Un cadre intégré est opaque dès que sa boîte coupe la vue et que son document est inaccessible.
- **Rien n’est jugé visible** (U79-B01, qui retire le calcul `seen` d’U79-A03). Aucune visibilité calculée, opacité, rognage par un conteneur, superposition ni test d’atteinte n’écarte un champ ou un cadre. Un champ sous une couche translucide, sans événements de pointeur (`pointer-events: none`), transparent (`opacity: 0`) ou rogné par un conteneur est masqué ; un cadre caché ou rogné est opaque. Seule compte la géométrie :
  - la boîte de l’élément (`getBoundingClientRect`, qui couvre une transformation par son rectangle englobant), coupée à la vue et au cadre qui le contient ;
  - sans boîte propre (`display: contents`), la boîte de son contenu (`Range.selectNodeContents`) ;
  - le document d’un cadre n’est parcouru que si ni ce cadre ni ses ancêtres ne sont transformés (hors simple translation), mis à l’échelle, tournés ou agrandis (`zoom`) : sinon les coordonnées de son contenu ne sont pas connues, et le cadre compte comme **opaque, situé par sa boîte** ;
  - une géométrie illisible (valeur non finie, exception sur un élément) marque le relevé (`u`) : la pièce est bloquée pour `Unlocated`.
- **Réponse.** Seulement des nombres :
  - `f` : `[identifiant, x, y, largeur, hauteur]` de chaque champ dont la boîte coupe la vue, en pixels CSS de la vue, coupé au cadre qui le contient ;
  - `o` : cadres intégrés non inspectables dont la boîte coupe la vue (`iframe` isolée ou d’une autre origine, `object` ou `embed` sans document accessible, `fencedframe`, cadre transformé…) ;
  - `r` (U79-A02) : la boîte de chacun de ces cadres dans la vue, `[x, y, largeur, hauteur]`. Sans `r`, ou si `r` n’en situe pas autant que `o`, les cadres ne sont pas situés ;
  - `e` : un document entièrement modifiable (`designMode`) ;
  - `m` : relevé arrêté à 256 champs ;
  - `u` (U79-B01) : une géométrie illisible ;
  - `d`, `w`, `h`, `sx`, `sy` (U79-B01 pour `d`, `w`, `h`) : le document (son origine temporelle `performance.timeOrigin`, propre à chaque document), les dimensions et le défilement de la vue au moment du relevé.
- **Champs.** `textarea`, `select`, tout `input` sauf `hidden`, `button`, `submit`, `reset` et `image` (mots de passe, cases et fichiers compris), racines `contenteditable`, rôles `textbox`, `searchbox`, `combobox` et `spinbutton`. L’identifiant est stable dans le document.
- **Échecs.** Monde refusé, évaluation en erreur ou en exception, réponse illisible, navigation ou changement de taille pendant le relevé, délai de `cdp::SURVEY_TIMEOUT` (1 s) dépassé : l’image part **sans relevé**, donc bloquée. Le monde est recréé à l’image suivante.
- **Sonde.** Tant que `Page.createIsolatedWorld` n’a pas répondu avec succès, aucune image n’est relevée. Depuis U79-A02, cette sonde ne retarde plus l’annonce de la sélection et des diagnostics US24.
- **Images encadrées** (U79-B01). Le relevé d’une image du flux est comparé au dernier relevé terminé avant elle, sur le même document (`RawFieldSurvey::concordant` : même document, mêmes dimensions, même défilement, mêmes champs aux mêmes places, mêmes cadres opaques, mêmes marques). S’ils diffèrent, ou si le défilement que le moteur donne pour l’image (`metadata.scrollOffsetX/Y`) diffère de celui du relevé, l’image est **`moving`** : rien ne dit lequel des deux elle montre. Une image `moving` est affichée en direct mais n’est jamais retenue dans une prise ni envoyée comme image fixe. Dès que le pilote est libre, une **capture vérifiée de relance** la suit et part dans le flux (accusé `cdp::STILL_ACK`, jamais transmis au moteur) : la page arrêtée a ainsi toujours une image encadrée. Si la page bouge encore, la relance est refusée et la prochaine image `moving` en redemande une.

### Capture vérifiée (U79-B01)

`PreviewInput::Capture { id }` → `EngineCommand::Capture { id }` → `EngineEvent::Captured { id, outcome }` → `TabSnapshot::still` (`StillCapture`, qualifiée par la navigation de la demande). Dans le pilote :

1. un relevé groupé (`Runtime.evaluate`, **une commande**, quel que soit le nombre de champs) ;
2. une image neuve, `Page.captureScreenshot` (`png`, depuis la surface, sans dépasser la vue) ;
3. un second relevé groupé ;
4. comparaison du document, des dimensions, du défilement et de la géométrie ; s’ils concordent, l’image part avec ce relevé (une seule position par champ) ;
5. sinon, ou si le document, la navigation ou la taille ont changé pendant la tentative, **une** nouvelle tentative ; puis un refus motivé (`CaptureRefusal`).

| `CaptureRefusal` | Cause | Raison affichée |
| --- | --- | --- |
| `Unsupported` | relevé non annoncé ou monde isolé non démontré | `Unsupported` |
| `NotReady` | page en chargement, autre document, autre taille, moteur perdu, onglet fermé, hôte remplacé, demande remplacée | `Moving` |
| `Moving` | les deux relevés différaient, deux fois ; U79-B02 : dimensions relevées autres que celles de la vue qui convertit les masques | `Moving` |
| `Failed` | relevé ou image illisible ou refusé deux fois, délai `cdp::CAPTURE_TIMEOUT` (5 s) dépassé ; U79-B02 : demande refusée à l’envoi vers le processus (`engine busy`, moteur fermé), ou sans réponse `STILL_TIMEOUT` (8 s) après la demande | `Missing` |

`TabState` ne refuse jamais la demande comme une entrée : son issue est toujours publiée dans `still`, tout de suite si elle ne peut pas partir. Une demande plus récente remplace la précédente. Une capture de relance en cours fait attendre la demande (quatre au plus).

La vue demande une capture vérifiée à chaque geste qui prend une image fixe : « Capturer la vue », le clic d’une sélection et « Enregistrer ». `WebProof::request_still` retient l’image montrée (`CoverageGap::Capturing`, « Vérification de la capture et de ses champs de saisie… », ajout désactivé) jusqu’à la réponse. Une image neuve de la navigation courante remplace l’image fixe ; arrivée pendant une sélection, elle attend l’image de la sélection. Un refus retient l’image pour sa raison, sans remède par un masque, et « Refaire la capture » (`preview-proof-recapture`) en redemande une. Choisir une image de la prise l’emporte sur une capture encore attendue.

### Couverture d’une image (`TabState`, `FieldCover`)

Chaque `PreviewFrame` porte `fields: FieldCover` :

- `rects` : les rectangles masqués d’office, en pixels CSS de sa vue ;
- `gap: Option<CoverageGap>` : la raison d’une couverture incertaine ;
- `frames` : la boîte dans la vue des cadres opaques, quand tous sont situés (U79-A02) ;
- `moving` (U79-B01) : les deux relevés qui encadrent l’image diffèrent ; l’image est retenue pour `Moving`, sans remède par un masque.

| `CoverageGap` | Cause | Un masque à la main peut-il la lever ? |
| --- | --- | --- |
| `Unsupported` | le moteur n’annonce pas `EngineCapabilities::field_survey` (aucun relevé n’est alors accepté) | non |
| `Missing` | aucun relevé n’accompagne l’image, ou la capture vérifiée a échoué | non |
| `Unlocated` | U79-B01 : la position d’un champ ou d’un cadre n’a pas pu être établie | non |
| `Moving` | U79-B01 : l’image est `moving`, ou la capture vérifiée a été refusée (la page a changé) | non |
| `Capturing` | U79-B01 : la capture vérifiée n’est pas encore revenue | non (attendre la réponse) |
| `Recorded` | l’image choisie pour la relecture vient du flux de l’aperçu | non (refaire une capture vérifiée) |
| `Stale` | le relevé reçu est celui d’une autre image | non |
| `OpaqueFrame` | un cadre intégré qui coupe la vue n’est pas inspectable | oui, s’il est situé (`frames`) et seulement en le couvrant ; non s’il n’est pas situé |
| `EditableDocument` | un document est entièrement modifiable | non |
| `TooMany` | plus de 256 champs | non |

Une incertitude non localisable l’emporte sur un cadre opaque situé dans la même image.

Les rectangles d’une image viennent de **son seul relevé** (U79-A02 : l’enveloppe avec le relevé précédent est retirée, elle laissait un formulaire disparu masquer la confirmation affichée à sa place) :

1. chaque champ relevé, avec une marge de 2 px CSS ;
2. le champ décalé du défilement de la page entre l’image (`metadata.scrollOffsetX/Y`) et le relevé (`sx`, `sy`). Une image peut encore montrer la page d’avant un défilement que le relevé voit déjà. Les deux positions sont masquées, pour couvrir aussi un champ fixe. Un cadre opaque situé l’est de même à ses deux positions.

Une image sans relevé, ou au relevé périmé, n’hérite d’aucun rectangle : elle est incertaine, donc bloquée.

### Application

- **Image fixe.** `WebProof::all_masks` = masques à la main + champs de l’image prise. La relecture les montre noirs, l’envoi les remplace dans les pixels, la fiche les compte dans `Masked areas` (un champ défilé peut compter deux rectangles).
- **Prise animée.** `ProofJob` sépare les masques manuels, communs à toute la prise, des champs relevés sur l’image fixe. `ClipRecorder::render_for_draft` exige des captures vérifiées et applique à chaque image ses propres champs et les masques manuels. Les contrôles de couverture s’appliquent à l’image fixe et à chaque image de l’enregistrement retenu.
- **Choisir une image de la prise** (`use_clip_frame`) la montre avec ses masques. Une capture vérifiée peut devenir l’image fixe. Une image du flux reste bloquée (`CoverageGap::Recorded`).
- **Origine des images.** La seconde capture contrôlée remplace la relecture du flux par une séquence de captures vérifiées. Les images du flux ne sont jamais mélangées aux captures servant à l’APNG joint. Un cadre opaque non couvert bloque l’envoi. Un changement de document ou de résolution invalide le cadrage. Le rendu refuse une coupe hors de l’image, même si la destination déclare accepter le format.

### Blocage

Seules comptent les pièces qui partiraient réellement (`WebProof::sent`) :

- l’image, s’il y a une capture et qu’elle est cochée ;
- la prise si elle est complète, vérifiée, cochée et admise par la destination (`MediaSupport`).

Une prise refusée par la destination est décochée et désactivée à l’écran : elle ne bloque pas et ne déclenche aucune alerte.

`WebProof::field_block(support)` rend ce qui retient encore l’ajout, sous la forme `FieldBlock { gap, maskable }` :

- **Cadre opaque situé** (`maskable: true`). Il retient l’ajout tant qu’un masque à la main ne couvre pas **toute** sa partie comprise dans la zone envoyée, c’est-à-dire la projection, ou l’image entière sans projection. Plusieurs masques peuvent se partager le cadre (`PixelRect::covered_by`). Un masque à côté du cadre, ou hors de la projection, ne compte pas. Un cadre entièrement hors de la projection n’est pas envoyé et ne retient rien. Sur une prise, les masques à la main valent pour chaque image. La relecture entoure chaque cadre encore ouvert (`preview-proof-opaque-<n>`, `WebProof::open_frames`).
- **« Masquer ce cadre »** (U79-B01, `preview-proof-mask-frame-<n>`, un bouton dans chaque cadre entouré) pose par `WebProof::add_mask` exactement le rectangle ouvert de ce cadre, en pixels de l’image, quelle que soit la réduction à l’écran : aucune ligne n’échappe à l’arrondi d’un glissement. Pour une prise, les rectangles ouverts sont ceux de toutes les images retenues. Le glissement libre et la règle de couverture intégrale restent. Aucun masque d’office ne peut être retiré : ce serait une décision de produit distincte (FR-079, SC-079).
- **Incertitude non localisable** (`maskable: false`) : image sans relevé, capacité non annoncée, relevé périmé, cadre non situé, document modifiable, trop de champs, géométrie inconnue, image `moving`, capture vérifiée refusée ou en cours. Aucun masque ne la lève. Il faut retirer la pièce (« Image » ou « Enregistrement » décochés) ou refaire la capture (« Refaire la capture »).

`WebProof::prepare_for_draft`, seul chemin d’ajout de la vue, refuse :

- `Image(FrameUnmasked)` pour un cadre situé à masquer ;
- `Image(FieldsUncovered)` sinon.

La fiche seule reste possible si la destination accepte les fichiers. Annuler le masque qui couvrait le cadre bloque de nouveau l’ajout des images concernées.

`preview-proof-fields`, juste avant « Dans le brouillon », dit :

- `Status` : « N zone(s) masquée(s) d’office sur l’image » ou « Aucun champ de saisie trouvé sur l’image ». U79-A03 : ce sont des **zones**, pas des champs ; aucune identité de champ n’est construite entre deux relevés (une image du flux peut encore porter deux positions d’un champ défilé ; une capture vérifiée, une seule) ;
- `Status` (U79-B01) : « Vérification de la capture et de ses champs de saisie… » tant que la capture vérifiée n’est pas revenue ;
- `Alert` : la cause (`CoverageGap::text`), puis soit « … bloqué jusqu’à ce que tu masques tout le cadre entouré dans la zone envoyée, ou que tu les retires », soit « … bloqué : un masque n’y supplée pas. Retire-les ou refais la capture » ;
- `Status`, cause comprise : « Il est masqué ou hors de la zone envoyée » ou « Les pièces concernées ne partent pas ».

Aucune confirmation explicite du type « j’ai vérifié chaque image » n’existe : c’est une décision de produit ouverte.

`WebProof::prepare` reste sans contrôle de couverture. Il masque, mais les tests de contrat US24 de `compose/attachments` l’emploient sans relevé. La vue ne l’appelle plus.

### Double

`FakeEngine` envoie avant chaque image un relevé. Par défaut, c’est celui d’une page sans champ, ce que sont ses images synthétiques, et il annonce alors la capacité. `FakeControl::set_fields(Some(relevé))` simule des champs, un cadre opaque situé ou non, etc. `set_fields(None)` : ni relevé ni annonce pour les onglets ouverts ensuite ; un onglet déjà ouvert reçoit des images sans relevé (`Missing`). U79-B01 : une capture vérifiée rend la dernière image envoyée à l’onglet avec son relevé (sans mouvement) ; sans relevé, `Unsupported` ; `FakeControl::set_capture_refusal` programme un refus.

### Compromis U79-B01

- **Surmasquage voulu.** Un champ invisible (`opacity: 0`, `visibility: hidden`, rogné, recouvert) est masqué, et ce qui est visible dessous l’est avec lui. Un cadre invisible ou rogné est opaque et bloque l’ajout jusqu’à « Masquer ce cadre ». Le contraire (juger la visibilité) laissait partir des champs lisibles : couche translucide, parent `display: contents` en `overflow: hidden`, cadre au bord rogné d’un pixel (revues RU79-R01 à R03).
- **Deux relevés ne garantissent pas une page animée.** Deux relevés concordants autour de l’image réduisent le risque qu’elle montre une autre géométrie ; ils ne rendent pas la capture atomique. Un champ qui passe ailleurs puis revient exactement entre les deux relevés, ou une animation purement visuelle qui ne change pas la géométrie relevée (transformation par le compositeur, `canvas`), échappe à la comparaison.
- **Images du flux.** Jusqu’à deux images peuvent être en transit. Le dernier relevé terminé avant l’arrivée de l’image peut donc être postérieur à son rendu. Les métadonnées permettent de retrouver son défilement, mais certains autres changements de géométrie échappent au contrôle. Une image issue du flux reste réservée à la relecture. Seule une capture vérifiée peut devenir une pièce fixe ou faire partie de l’animation jointe.
- **Coût du flux.** Chaque image `moving` déclenche, quand le pilote est libre, une capture vérifiée de relance (deux relevés et une image, deux fois au plus). Sur une page dont un champ bouge sans cesse, ces captures peuvent s’enchaîner, même sans preuve en cours. Leur coût et leur latence réels restent à mesurer. La limite d’une demande par seconde concerne les captures de l’enregistrement.
- **Prise.** Une transition qui ne laisse aucune image encadrée n’apparaît pas dans la prise : la sûreté passe avant la fidélité. Une fin de prise sur une page qui bouge encore peut manquer son dernier état.

### U79-B02 : capture refaite, attente bornée, clavier de la relecture

Corrections de la revue RU79B-R01 :

- **« Refaire la capture » après une navigation.** `WebProof::apply_still` accepte une capture de la navigation courante de l’onglet, même si l’image fixe venait d’une autre navigation ou d’une autre taille de vue. L’image prend alors la navigation, l’adresse, la vue et l’instant de la nouvelle capture. Tout ce qui appartenait à l’ancienne page est retiré : marques à la main (zones et masques), cible et sa zone (la fiche dit « capture only, the target was dropped after the page changed »), erreurs d’une autre navigation, prise. Les cadres viennent du relevé de la nouvelle image. Une réponse d’une navigation déjà quittée n’est jamais posée : l’image reste retenue (`Moving`). U79-B03 : un changement d’adresse dans la même navigation (`pushState`, ancre) compte aussi comme une autre page ; dans la même navigation, à la même adresse, les marques ne restent que si les deux images montrent la même position (voir « U79-B03 »).
- **Attente bornée, reprise par l’utilisateur.** Le pilote (`driver.rs`) résout aussitôt en `Failed` une capture que le processus refuse à l’envoi (`engine busy`, moteur fermé), ou qui ne part pas après un tel refus. Il borne l’attente de chaque demande à `STILL_TIMEOUT` (8 s), comptés dès son acceptation par l’onglet, file d’attente de la pompe comprise ; une réponse tardive est écartée. `WebProof::tab_closed` (onglet rouvert, hôte remplacé, moteur perdu) oublie la capture attendue et la réponse gardée pendant une sélection : l’image reste retenue pour `Moving`, et « Refaire la capture » reste proposé. Rien ne reprend seul : la reprise est ce bouton. Fenêtres connues, non fermées (revue RU79B-R02) : une demande placée derrière une capture de relance lente peut échouer en `Failed` alors que la pompe aurait répondu ; après une réouverture sous un autre `TabId`, une nouvelle demande peut rester sans effet jusqu’à son échéance publiée.
- **Clavier de la relecture.** Tant que la relecture couvre la surface, rien n’est transmis à la page : ni touche, ni texte. Tab et Maj+Tab parcourent ses boutons, dont le « Masquer » de chaque cadre ; Entrée et Espace activent le bouton focalisé. Hors relecture, rien ne change : les touches vont à la page, Tab compris.
- **Bouton de chaque cadre.** Il est ancré au coin du cadre qui laisse le plus de place dans l’image. U79-B03 (correction, revue RU79B-R02) : sa position est ensuite bornée par sa largeur et sa hauteur mesurées au rendu et par les dimensions de l’image affichée, sur les quatre bords (`mask_button_origin`) ; avant la première mesure, une taille supposée de 90 × 24 px sert le temps d’un rendu. Il reste entier dans l’image tant qu’elle est au moins aussi large et haute que lui ; plus étroite (le bouton mesure 65 px en anglais et 87 px en français dans les tests de vue), il est collé à son bord gauche et déborde à droite. Son nom accessible est propre au cadre (« Mask frame 2 » / « Masquer le cadre 2 ») ; son libellé visible est court (« Mask » / « Masquer »), contenu dans ce nom.
- **Dimensions.** Deux relevés sans page connue (document et dimensions) ne concordent pas. Les dimensions relevées (`innerWidth`, `innerHeight`) sont comparées à celles de la vue qui convertit les masques (`FieldCover::from_survey`) : un écart rend l’image du flux `moving` et refuse la capture fixe (`Moving`), le chemin « la page a bougé ».

### U79-B03 : Retina, navigation interne, bouton borné

Corrections de la revue RU79B-R02 :

- **Deux résolutions d’une même vue.** À 200 %, la capture vérifiée et les images du flux peuvent avoir deux résolutions (constaté sur Chrome 157 après un passage de 100 % à 200 % : capture et captures de relance en 964 × 660, images du flux en 482 × 330). `use_clip_frame` accepte toute image de la prise de la même navigation et de la même vue CSS, dans les deux sens. Les marques à la main (zones et masques) suivent dans le repère de la nouvelle image (`PixelRect::rescaled`, arrondi vers l’extérieur) seulement si les deux images montrent la même vue, la même adresse et la même position : même document, mêmes dimensions et même défilement relevés (`FieldCover::page`, `FieldCover::same_place`). Sinon, ou sans page située pour l’une d’elles, elles sont retirées et `preview-proof-image-note` le dit (`ImageNote::MarksDropped`). Les masques d’office viennent toujours du relevé de l’image choisie. La même règle vaut pour une capture refaite (`apply_still`). Un refus (image absente, autre navigation ou autre vue) est dit aussi (`ImageNote::FrameRefused`).
- **Navigation interne.** Une image de la prise publiée avec une autre adresse (`ClipFrame::url`) est une autre page : adresse et instant suivent l’image, la cible est retirée, les marques aussi.
- **Bouton « Masquer ».** Voir « Bouton de chaque cadre » plus haut.

Limites de cette passe :

- l’adresse d’une image est celle que l’onglet publie avec elle : une image rendue juste après un `pushState` mais arrivée avant son événement porte encore l’ancienne adresse ;
- la zone de l’élément choisi (relevée en CSS à la sélection) n’est pas retirée quand la position change dans la même page ; l’annotation de l’élément et le recadrage en dépendent, jamais un masque ;
- pour joindre l’APNG, toutes les captures vérifiées doivent correspondre à la même adresse, au même document, à la même vue et aux mêmes dimensions en pixels que l’image fixe. À 200 % comme à 100 %, une différence de résolution ou un recadrage hors limites bloque l’ajout. Chaque capture reçoit ses propres masques de champs, plus les masques manuels communs à la prise.
- dans la recette, le flux d’une page immobile n’a plus publié d’image après un passage de 100 % à 200 %, ou après un défilement dans un onglet ouvert directement à 200 % ; constat non élucidé, hors de cette passe (pilote CDP). U23-A01 en a trouvé une cause probable (taille envoyée pendant une capture, puis écrasée par Chrome), sans avoir rejoué ce constat précis.

### U23-A01 : l’image montrée est celle de la vue annoncée

Constat des recettes RC79B-A01 et A02 (écran à 200 %) : des aperçus neufs montraient le quart haut gauche de la page, agrandi deux fois, ou restaient à 1024 × 768 à 100 % ; la capture de ces derniers était refusée avec un faux motif (« La page a changé… »). Reproduit avec le pilote seul et le vrai `chrome-headless-shell` 157 (recette `u23a01_apercus_neufs_a_200_pour_cent`).

Cause, lue dans la trace CDP : pendant `Page.captureScreenshot`, Chrome modifie l’émulation de la page, puis restaure à la réponse l’émulation qu’il avait au départ. Un `Emulation.setDeviceMetricsOverride` envoyé entre les deux était écrasé : la page retombait à l’ancienne taille. Et les images du flux émises pendant la capture pouvaient être le coin haut gauche de la page (métadonnées `deviceWidth` 1112 pour une vue de 556). US79 a introduit ces captures (captures vérifiées et captures de relance) : le défaut n’existe pas sur `844ad42`.

Règles du pilote (`cdp.rs`) et de l’onglet (`TabState`) :

- **Taille retenue pendant une capture.** Tant qu’une image de capture attend sa réponse, une taille ou un changement de premier plan n’est pas envoyé ; à la réponse, la dernière taille part, puis la diffusion est relancée. La tentative en cours, faite sur l’ancienne vue, est recommencée.
- **Image sans réponse.** Sur une page immobile, Chrome peut ne jamais répondre à l’image d’une capture (vu dans la recette US24). À l’expiration de la capture (`CAPTURE_TIMEOUT`) ou quand un nouveau document est validé, elle n’est plus attendue.
- **Images du flux écartées.** Ni relevée ni montrée, mais accusée au moteur : une image reçue pendant une capture, une image dont les métadonnées (`deviceWidth`, `deviceHeight`) annoncent une autre vue, une image qui n’a pas les proportions de la vue (l’ancienne surface réduite). Une image écartée pendant une capture peut être remplacée par une capture vérifiée (voir U23-A03 à A05). Une capture de relance relevée à une autre taille que la vue n’est pas montrée non plus.
- **Côté onglet.** L’image d’une autre vue reste affichée mais périmée (`frame_is_stale`) : grisée, « Image figée de la page », jamais retenue dans une preuve. (U23-A02 : le refus par les proportions de l’ancienne vue est remplacé par l’époque de la vue.)
- **Page restée à une autre taille.** Un relevé dont les dimensions diffèrent de la vue, sans taille en attente de réponse ni capture chez le moteur, fait renvoyer la vue, deux fois au plus de suite (`MAX_SIZE_REPAIRS`). Une capture vérifiée d’une telle page est refusée avec son vrai motif (`CaptureRefusal::Resized`, « La page n’a pas encore pris la taille de l’aperçu. Refais la capture dans un instant. »). Une image du flux relevée ainsi reste `moving`.

La règle d’US79 est inchangée : seule une capture vérifiée part.

Mesure (pilote seul, vrai Chrome, sans application ni écran, page à quatre repères de couleur, 40 aperçus neufs ouverts à 1024 × 768 à 100 % puis passés à 556 × 797 à 200 %) : sur `07c97e6`, 26 justes sur 40 au calme, 34 sous charge, 4 quand la taille part pendant une capture ; sur `844ad42`, 40 sur 40 ; corrigé, 40 sur 40 dans les trois cas, sans aucune image fausse montrée en route. Détail : reçu `handover-U23-A01.md` du run.

### U23-A02 : constats de la relecture RU23-R01

- **Époque de la vue.** (U23-A03 : `Resized` part désormais avec la première image qui prouve la vue, voir plus bas.) Le pilote envoie `EngineEvent::Resized(vue)` dès qu’il prend en compte une taille, même retenue pendant une capture. Les événements d’un onglet arrivent dans l’ordre : toute image transmise ensuite est de cette vue, toute image transmise avant d’une vue antérieure. L’onglet écarte une image tant que la dernière vue annoncée n’est pas la vue demandée, quelles que soient ses proportions (1024 × 768 à 100 %, puis 512 × 384 à 200 % : mêmes pixels, autre vue). Côté pilote, une image retenue pour son relevé pendant le changement de taille est accusée, pas transmise. Un moteur qui n’annonce jamais sa vue (les doubles de test) n’est pas jugé ainsi. Le contrôle des proportions ne reste que dans le pilote, pour les images que Chrome livre avec la nouvelle vue mais depuis l’ancienne surface.
- **Pas de sélection sur une image périmée.** Une sélection dont l’image affichée est d’une autre vue ou d’une autre page (U23-A03 : ou dite périmée par le pilote) est refusée (`InputRefusal::StaleFrame`) : « L’image n’est pas encore à jour. Attends qu’elle se rafraîchisse, puis clique à nouveau. » (EN : « The image isn’t up to date yet. Wait for it to refresh, then click again. »). Refus immédiat d’après l’état publié ; si l’onglet le constate après coup, la sélection se termine aussitôt sur la cause (`Drifted(Resized)` ou `Drifted(Navigated)`), sans attendre de réponse du moteur.
- **Image écartée remplacée.** Une image du flux écartée pendant une capture reste à remplacer jusqu’à ce qu’une image de la vue parte (du flux ou d’une capture vérifiée montrée). Si rien ne l’a remplacée à la fin de la capture (réussie, refusée ou expirée), une capture de relance suit, même quand la capture terminée en était déjà une ; au plus `MAX_RELAUNCHES` (2) de suite sans remplacement. Une page animée n’en déclenche pas : son image suivante du flux part dès la réponse de l’image de capture (attente bornée par `CAPTURE_TIMEOUT`). La diffusion n’est pas relancée pour cela : sur le vrai moteur, la première image d’une diffusion relancée juste après une capture était parfois celle de l’émulation de la capture, recadrée mais annoncée avec les métadonnées et les proportions de la vue (constaté pendant la mise au point d’U23-A02, 10 aperçus sur 40 sous charge).
- **Arrêt différé.** Un onglet masqué pendant une capture retient l’arrêt de la diffusion ; si la page navigue avant la réponse, l’arrêt part avant que l’attente soit vidée.
- **Rejets persistants.** Deux images de suite (`REJECTS_BEFORE_CHECK`) écartées pour une autre vue, hors capture et hors taille en attente de réponse, font relever la page seule, sans image : un relevé à une autre taille fait renvoyer la vue (réparation d’U23-A01, bornée par `MAX_SIZE_REPAIRS`). Deux relevés au plus par série de rejets ; une image de la vue ou une nouvelle taille ouvre une nouvelle série. Cela couvre une restauration tardive de l’ancienne émulation et les images sans métadonnées.

`field_block` et `Shot::verified` ne changent pas : seule une capture vérifiée part.

### U23-A03 à A05 · Récupération après une image écartée

- **Image périmée.** Quand une capture fait écarter une image du flux, le pilote attend son remplacement jusqu’à la fin de cette capture ou pendant une seconde, au premier des deux termes. Sans remplacement, il envoie une fois `EngineEvent::Outdated`. L’onglet garde l’image, affiche « Image périmée » (EN « Outdated image ») et refuse la sélection (`StaleFrame`) jusqu’à la prochaine image admise. Une capture demandée et vérifiée à la bonne taille peut elle-même remplacer l’image écartée et éviter un clignotement pendant une animation.
- **Relances espacées.** Les deux premières captures de relance partent sans attente, puis le pilote attend 5 s, 10 s et enfin 30 s entre les tentatives. Une seule part à la fois. Les relances cessent au remplacement de l’image, au masquage de l’onglet, à la mort du moteur ou au plantage du rendu, même si le canal reste ouvert.
- **Taille en attente.** Après `Ready`, seule la dernière demande de taille compte. Sans réponse de Chrome après 5 s, le pilote la renvoie une fois avec un nouvel identifiant. Si une capture est en cours, il attend la réponse de son image pour envoyer la taille. La diffusion reprend à la confirmation ou après 5 s supplémentaires sans réponse. Une réponse tardive à une demande remplacée ou expirée est sans effet.
- **Vue annoncée sur preuve.** Tant qu’une taille est en attente, le pilote écarte les images du flux. Ensuite, il annonce `EngineEvent::Resized(vue)` avec la première image dont les métadonnées ou le relevé prouvent la taille. Une capture ne peut annoncer la vue que si son image a été demandée après la fin de l’attente et relevée à cette taille. La vue du lancement compte comme annoncée.
- **Page immobile.** Si l’unique image de la nouvelle vue n’a pas de métadonnées et que son relevé expire ou échoue, elle est accusée et la récupération ci-dessus prend le relais. Une image encore retenue pour son relevé ne clôt pas l’attente.
- **Relevé dû après des rejets.** Deux rejets de suite rendent un relevé de la page seule dû ; il reste dû tant que le pilote est occupé (relevé, image retenue, capture) et part dès qu’il est libre. Seuls les relevés lancés comptent pour la borne (`MAX_SIZE_REPAIRS` par série).
- **Document révolu.** À la validation d’un nouveau document, l’image dont le relevé est en cours et les images retenues sont accusées au moteur : aucune n’est transmise, même si leur relevé répond après le chargement du nouveau document.
- **File pleine.** Une taille refusée par la file du moteur (`engine busy`) est renvoyée toutes les 100 ms, la dernière demandée seulement, jusqu’à ce que la file l’accepte ; le délai de confirmation par Chrome commence à l’envoi effectif. Au-delà de `RESIZE_RETRY_TIMEOUT` (5 s) depuis le premier refus, plus de renvoi : l’image reste périmée et l’erreur visible. Une relance du moteur reçoit la taille courante à `Ready`.
- **Focus.** Après « Masquer », le focus va à un bouton qui existe après l’ajout du masque : les boutons restants sont comptés après l’ajout, car le masque peut couvrir d’autres cadres ; sinon à « Ajouter au brouillon ».

`field_block` et `Shot::verified` ne changent pas : seule une capture vérifiée part.

### Limites relevées par la revue RU79B-R01

Une valeur peut encore partir **sans masque ni refus** dans ces cas, antérieurs à U79-B01 sauf mention :

- racine fantôme **fermée** : invisible pour un script, ses champs ne sont pas relevés ;
- **`canvas`** : son contenu n’est pas un champ ;
- **débordement** d’un `contenteditable`, et défilement interne ou `sticky` encore en mouvement ;
- **valeur recopiée hors champ** par la page (aperçu, récapitulatif, suggestion) ;
- **zoom** de la page (pincement, zoom du navigateur) : décalage non reconstruit ;
- **mouvement transitoire** : un champ qui passe ailleurs puis revient entre deux relevés ; une horloge ou une vidéo sans changement géométrique ne provoque aucun refus ;
- **cadre distribué dans un `slot` transformé** : l’`iframe` d’une racine fantôme, distribuée dans un `slot` dont un ancêtre est transformé, peut échapper au contrôle des ancêtres et être parcourue comme un cadre simple.

Une recette antérieure à DEV-INS-166 a montré une valeur lisible dans une image du flux après changement de densité. Les images du flux restent désormais limitées à la consultation. La prise joignable se compose exclusivement de captures vérifiées et garde les limites de ces captures.

Sont couverts : les champs ordinaires préremplis, les racines ouvertes, les cadres accessibles simples, le défilement interne stabilisé et le `sticky` stabilisé.

### Limites connues

Ces fuites existaient avant US79. Le relevé les **réduit** ; il ne les ferme pas.

- **Capture et relevé non atomiques.** Depuis U79-B01, l’image fixe est encadrée par deux relevés concordants et une image du flux par le relevé précédent et le sien ; voir « Compromis U79-B01 » pour ce que cela ne garantit pas. U79-B01 supprime la variante d’U79-A03 (champ devenu invisible entre l’image et le relevé) : la visibilité n’est plus jugée.
- **Position intermédiaire d’un champ animé**, champ transitoire : il peut échapper au relevé de l’image qui le montre. Depuis U79-A02, plus aucune enveloppe avec le relevé précédent ne le rattrape.
- **Conteneur défilant** (`overflow: scroll`) : seul le défilement de la page principale est compensé. Les rectangles sont aussi coupés à la vue avant compensation : un champ sorti de la vue au moment du relevé peut manquer.
- **`iframe` transformée ou agrandie** : depuis U79-B01, son document n’est plus parcouru, elle est opaque et située (blocage levable par « Masquer ce cadre »). **Zoom de la page entière** (pincement), contenu qui déborde d’un `contenteditable` : décalage non reconstruit, fuite possible sans blocage.
- **Racines fantômes fermées** : invisibles pour un script, leurs champs ne sont pas relevés et rien ne le signale.
- **`canvas`**, **texte recopié par la page** hors d’un champ (aperçu, récapitulatif, suggestion de remplissage) : hors relevé, sans signal.
- Un PDF, un média ou une image intégrés sans document accessible (`object`, `embed`, greffon) restent comptés comme cadres opaques, par prudence, quel que soit leur type de contenu : blocage levable en les masquant.
- **Fenêtres théoriques introduites, écrites sans être fermées** : une image retenue de l’ancien document peut être publiée après un changement de document, mais **sans** relevé, donc bloquée ; chaque image attend un parcours complet du DOM, si bien que l’attente cumulée des images en file n’est pas bornée par la seule seconde du relevé actif.

## Sélecteurs accessibles

| Sélecteur | Rôle | Libellé EN / FR |
| --- | --- | --- |
| `preview-proof-instruction` | TextBox | Instruction for the proof sheet (optional) / Consigne pour la fiche de preuve (facultative) |
| `preview-proof` | Button (déplié exposé) | Prepare a proof for the draft / Préparer une preuve pour le brouillon |
| `preview-proof-tray` | Group | Proof actions / Actions de preuve |
| `preview-proof-pick` | Button | Select an element / Choisir un élément |
| `preview-proof-capture` | Button | Capture the view / Capturer la vue |
| `preview-proof-record` | Button | Record (30 s max) / Enregistrer (30 s max) |
| `preview-proof-unavailable` | Label | Not available with this engine: … / Indisponible avec ce moteur : … |
| `preview-proof-start-refusal` | Alert | `StartRefusal::text` |
| `preview-proof-close` | Button | Close proof actions / Fermer les actions de preuve |
| `preview-proof-hint` | Status | Click an element in the page. Esc cancels. / Clique sur un élément de la page. Échap annule. (puis Reading the element… / Lecture de l’élément…) |
| `preview-proof-cancel-pick` | Button | Cancel / Annuler |
| `preview-proof-recording` | Status | Recording · N s of 30 s · typing paused / Enregistrement · N s sur 30 s · saisie suspendue |
| `preview-proof-stop` | Button | Stop / Arrêter |
| `preview-notice` | Alert | Typing is paused while recording / La saisie est suspendue pendant l’enregistrement |
| `preview-proof-review` | Dialog | Proof for the draft / Preuve pour le brouillon |
| `preview-proof-title`, `preview-proof-meta` | Heading, Label | Proof · origine ; page CSS, échelle, taille de l’image |
| `preview-proof-discard` | Button | Discard this proof / Abandonner cette preuve |
| `preview-proof-drift` | Alert | `DriftCause::text` ou motif de la cible |
| `preview-proof-repick` | Button | Select again / Refaire la sélection |
| `preview-proof-keep-capture` | Button | Keep only the capture / Garder uniquement la capture |
| `preview-proof-target` | Label | Element: … / Élément : … ; No element: capture only / Aucun élément : capture seule |
| `preview-proof-tool-zone`, `preview-proof-tool-mask` | CheckBox | Drag: annotate a zone / Glisser : annoter une zone ; Drag: mask an area / Glisser : masquer une zone |
| `preview-proof-element-zone` | CheckBox | Outline the element / Entourer l’élément |
| `preview-proof-project` | CheckBox | Send only around the zones / Envoyer seulement autour des zones |
| `preview-proof-undo` | Button | Undo the last mark / Annuler la dernière marque |
| `preview-proof-image` | Image | Final proof image, W × H pixels, N marks. Drag to annotate or mask. |
| `preview-proof-no-capture` | Alert | No capture for this proof… / Aucune capture pour cette preuve… |
| `preview-proof-clip-status` | Status ou Alert (incomplète) | `ClipEnd::text` · durée · images |
| `preview-proof-clip-prev`, `preview-proof-clip-next`, `preview-proof-clip-frame` | Button, Status | Previous frame / Next frame ; Frame i of n / Image i sur n |
| `preview-proof-image-note` | Alert | U79-B03 : `ImageNote::text`, « Your marks were removed: this image doesn’t show the page at the same place. Place them again. » / « Tes marques ont été retirées : cette image ne montre pas la page au même endroit. Pose-les de nouveau. » ; « This recording frame can’t become the image. » / « Cette image de l’enregistrement ne peut pas devenir l’image. » |
| `preview-proof-diagnostics` | Group | Errors to include / Erreurs à joindre |
| `preview-proof-diag-title` | Heading | Errors to include / Erreurs à joindre |
| `preview-proof-diag-<i>` | CheckBox | ligne exacte du diagnostic ; sa case (`preview-proof-diag-<i>-mark`) est alignée sur le titre et la note (US79) |
| `preview-proof-fields` | Status ou Alert | US79 : N areas are masked automatically on the image / N zones sont masquées d’office sur l’image (U79-A03), ou couverture incertaine et ajout bloqué ; U79-B01 : Checking the capture and its input fields… / Vérification de la capture et de ses champs de saisie… |
| `preview-proof-opaque-<n>` | Group | U79-A02 : Embedded frame {n+1} to mask / Cadre intégré {n+1} à masquer (contour sur l’image relue) |
| `preview-proof-mask-frame-<n>` | Button | U79-B01 : pose exactement le rectangle ouvert du cadre. U79-B02 : nom Mask frame {n+1} / Masquer le cadre {n+1}, libellé visible Mask / Masquer, atteint par Tab. U79-B03 : position bornée à l’image par la taille mesurée du bouton |
| `preview-proof-recapture` | Button | U79-B01 : Capture again / Refaire la capture (image retenue sans remède par un masque) |
| `preview-proof-diag-note` | Label | Never sent: request headers, cookies, request bodies. |
| `preview-proof-diag-unavailable`, `preview-proof-diag-none` | Label | capacités absentes ou aucune erreur |
| `preview-proof-send` | Group | What goes to the draft / Ce qui part dans le brouillon |
| `preview-proof-send-sheet`, `preview-proof-send-image`, `preview-proof-send-clip` | CheckBox | Sheet / Fiche, Image, Recording / Enregistrement |
| `preview-proof-clip-note` | Label | prise incomplète ou format non admis |
| `preview-proof-sheet` | Group | Exact sheet to send / Fiche exacte envoyée |
| `preview-proof-notice` | Alert | `ProofRefusal::message` |
| `preview-proof-confirm` | Button | Add to this session’s current draft / Ajouter au brouillon actuel de la session |
| `preview-proof-cancel`, `preview-proof-attach` | Button | Cancel / Annuler ; Add to draft / Ajouter au brouillon (Adding… / Ajout…) |
| `("preview-attached", i)` | Button (déplié exposé) | Preview <nom> / Aperçu de <nom> (pièces image et enregistrement) |
| `attached-preview-panel` | Image | <nom> · W × H px ; <nom> · recording, N frames, first frame shown |
| `("remove", i)` | Button | Remove <nom> / Retirer <nom> (existant) |

## Fixture rendable (captures par le coordinateur)

Les tests montés de `crates/inser-agents-ui/src/review/preview/proof/tests.rs` assemblent chaque état en 640 × 480 sur le double. Pour une capture, reprendre `ready` :

```rust
let caps = EngineCapabilities::full("fake").with_proof(true, true); // ou full("réel") : capacités absentes
let (engine, control) = FakeEngine::new(caps);
set_preview_host(cx, Some(Arc::new(PreviewHost::new(Ok(Arc::new(engine)), profils_temporaires))));
let id = open_verified(cx, "desk-a", lien_vérifié_127_0_0_1);
// Vue : cx.new(|cx| PreviewPane::new(id, "desk-a", window, cx)).
control.emit(tab, EngineEvent::Frame { png: encode_png(&RgbaImage::filled(320, 200, couleur)), ack: 1 });
control.emit(tab, EngineEvent::RequestFailed { method: "GET".into(), url: ".../api/save?session=x".into(), status: Some(500), failure: None, at_ms });
control.set_element(Some(RawElement { tag: "button".into(), name: Some("Save".into()), .. }));
// États : bande (clic sur preview-proof), sélection (preview-proof-pick), relecture (clic dans la
// surface), décalage (preview-reload), enregistrement (preview-proof-record), prise incomplète
// (control.kill(tab)), format refusé (set_proof_media_support avec clip à false).
```

## Recette sur la vraie fenêtre (coordinateur)

Sur un profil temporaire du lanceur, répéter le parcours sous Kernel puis Bash local avec un moteur d’aperçu enregistré et un profil vérifié. Utiliser uniquement des pages témoins servies en local. Sous Bash, vérifier que la session accepte les fichiers et ouvrir **Terminal local** à la main pour y démarrer le serveur.

1. **Page témoin.** Elle contient un bouton décalé `Save` (position absolue), un champ `token` prérempli et un script qui appelle `fetch('/api/save?session=demo-secret')`. Le serveur répond 500 à cet appel et 404 à `/api/other`.
2. Ouvrir l’aperçu depuis la fiche (`agents-sp-server-preview-0`), puis cliquer `preview-proof`.
   - Avec le moteur réel, après la démonstration au lancement : `preview-proof-pick` est actif et `preview-proof-unavailable` absent.
   - `preview-proof-pick`, puis un clic sur `Save` : `preview-proof-target` indique `button` et `Save`. `preview-proof-diagnostics` liste la requête `…/api/save?session=*** -> 500` et l’avertissement de console.
   - Avec un moteur sans ces capacités, ou avant la démonstration : `preview-proof-unavailable`, et la capture seule reste possible.
3. **Capture.** `preview-proof-capture`, puis masquer le champ `token` (`preview-proof-tool-mask` et glisser) et annoter le bouton (`preview-proof-tool-zone` et glisser).
   - Vérifier dans `preview-proof-sheet` l’adresse expurgée (`session=***`).
   - Vérifier dans le fichier final, relu hors du panneau, que le champ masqué est noir.
4. **Taille.** Changer la largeur de la colonne pendant la relecture : `preview-proof-drift` apparaît. Utiliser `preview-proof-keep-capture`, ou fermer et refaire la sélection.
5. **Enregistrement.** Sur une page légère dont un compteur change régulièrement à côté des champs, déclencher `preview-proof-record`. Vérifier le décompte, la saisie refusée (`preview-notice`) et l’arrêt automatique à 30 s. Refaire le contrôle à 200 %.
   - Vérifier que la prise contient au moins deux captures vérifiées du même document et de mêmes dimensions. Parcourir les images, vérifier les masques automatiques des champs et poser un masque manuel sur une autre zone.
   - Vérifier que **Enregistrement** est décoché. Le cocher explicitement et conserver **Fiche** et **Image**.
6. **Brouillon.** Choisir **Ajouter au brouillon** (`preview-proof-attach`). Vérifier que les trois pièces apparaissent séparément, sans départ de message.
   - Ouvrir le PNG et l’APNG avec `("preview-attached", i)`. L’aperçu de l’animation doit afficher sa première image. Contrôler séparément le recadrage et les masques dans le PNG final et dans chaque image du fichier animé.
   - Retirer une pièce avec `("remove", i)` et vérifier que les deux autres restent dans le brouillon. Vérifier l’absence des valeurs masquées, des diagnostics non cochés, des cookies, des en-têtes et des corps de requête dans les pièces retenues.
   - Lors d’un essai d’envoi volontaire, contrôler les fichiers reçus séparément de la réponse du modèle. Une réponse tirée de la fiche ne démontre aucune lecture de l’APNG.
7. **Arrêt et interruption.** Sur une deuxième prise, utiliser `preview-proof-stop`. Sur une autre, interrompre le processus `chrome-headless-shell` de cet onglet de test. Vérifier que `preview-proof-clip-status` signale la prise incomplète et que `preview-proof-send-clip` est désactivée.
8. Refaire le parcours en français et en anglais.

## Tests

```
cargo test --offline --locked -p inser-core --lib backend::preview
cargo test --offline --locked -p inser-agents --lib compose::attachments
cargo test --offline --locked -p inser-agents --lib review::preview
cargo test --offline --locked -p inser-agents-ui --lib review::preview
cargo test --offline --locked -p inser-agents-ui --lib thread::attachments
```

US79 : `us79_*` dans `backend::preview::proof::tests` (masques image par image, couverture, défilement, cadre opaque situé et masque qui le couvre), `backend::preview::tests_proof_engine` (relevé du pilote sur paquets inventés, cadres situés, sonde du monde isolé), `review::preview::proof::tests` (`inser-agents` : blocage des seules pièces jointes, retrait, masque qui couvre le cadre dans la zone envoyée, masques de la prise) et `review::preview::tests::us79` (`inser-agents-ui` : alignement sous « Erreurs à joindre », signal du champ, blocage, cadre entouré puis masqué, aucune alerte pour une prise refusée ; U79-A03 : glissement sorti de l’image sur un cadre au bord d’une image réduite, zones masquées annoncées).

U79-B01 : `u79b_*` dans `tests_proof_engine` (capture encadrée, une commande par relevé avec 200 champs, page qui bouge une fois puis se fige, page qui bouge toujours, document remplacé, refus et délai, image `moving` suivie d’une capture de relance, image rendue avant le relevé précédent), `proof::tests` (capture publiée par `TabState`, prise sans image `moving`, concordance), `review::preview::proof::tests` (image retenue puis remplacée, refus puis reprise, page sans champ ni cadre : mêmes pixels, capture revenue avant la sélection) et `review::preview::tests::us79` (« Masquer ce cadre » sur une image réduite, vérifié dans les pixels du PNG joint ; capture refusée puis refaite ; anglais et français).

U79-B02 : `u79b2_*` dans `tests_proof_engine` (capture refusée à l’envoi résolue aussitôt ; attente bornée dès la demande, réponse tardive écartée), `proof::tests` (dimensions relevées comparées à la vue ; la concordance sans page est refusée), `review::preview::proof::tests` (capture refaite après navigation ; onglet perdu, attente et réponse gardée purgées) et `review::preview::tests::us79` (clavier de la relecture, boutons des cadres en bande entiers dans l’image, noms distincts ; anglais et français).

U79-B03 : `u79b3_*` dans `review::preview::proof::tests` (image de la prise à deux résolutions dans les deux sens, marques suivies ou retirées, refus dit ; navigation interne comptée comme une autre page), `review::preview::tests` (flèches de la prise dans la vue rendue, à deux résolutions ; « Masquer » borné sur une image de 100 points, bandes entre x = 50 et 54 ; anglais et français) et la recette `u79b3_retina_capture_puis_image_de_la_prise` (vrai moteur, 200 %).

U23-A01 : `u23a01_*` dans `tests_proof_engine` (taille retenue pendant une capture puis envoyée ; capture sans réponse ; images du flux écartées pendant une capture, par leurs métadonnées ou leurs proportions ; vue renvoyée à une page restée à une autre taille, bornée ; capture de relance d’une autre taille non montrée ; refus `Resized` en anglais et en français), `proof::tests` (image de l’ancienne vue périmée, puis refusée), `review::preview::tests::us79` (focus dans la relecture après « Masquer » au clavier), `review::preview::proof::tests` (libellé « Capture · 3 frames » après « Refaire la capture ») et la recette `u23a01_apercus_neufs_a_200_pour_cent` (`INSER_DENSITY_TABS`, `INSER_DENSITY_CAPTURE_ONLY`, `INSER_DENSITY_TRACE`).

U23-A02 : `u23a02_*` dans `tests_proof_engine` (image écartée remplacée même si la capture échoue ou expire, bornée ; page animée reprise à la fin de l’image de capture ; époque de la vue annoncée, images retenues de l’ancienne vue accusées ; arrêt différé envoyé à la navigation ; relevé indépendant borné après des rejets persistants ; sélection refusée dès l’envoi), `proof::tests` (image d’une ancienne vue de mêmes proportions écartée, sélection refusée et motivée en anglais et en français), `review::preview::tests::us79` (focus après « Masquer » sur le second de deux cadres) et la recette `u23a01_apercus_neufs_a_200_pour_cent` avec `INSER_DENSITY_ANIMATED` (page animée, captures répétées : écart le plus long entre deux images et images fausses ou noires).

U23-A03 : `u23a03_*` dans `tests_proof_engine` (relances espacées après les relances bornées, arrêt par une image de la vue ou l’onglet masqué ; la pompe les fait partir d’elle-même ; image dite périmée par le pilote ; taille annoncée après confirmation et relevé, ou par les métadonnées ; capture de relance qui n’annonce la vue qu’après confirmation ; relevé dû gardé quand le pilote est occupé ; image d’un document révolu jamais transmise ; taille refusée par la file pleine renvoyée puis bornée), `review::preview::tests::us79` (« Image périmée » au lieu de « En direct », anglais et français ; focus quand un masque couvre aussi un autre cadre) et la recette `u23a01_apercus_neufs_a_200_pour_cent` avec `INSER_DENSITY_WATCH_S` (durée d’observation de la page animée).

Recette opt-in sur le vrai moteur, avec des pages témoins servies en boucle locale :

- un champ prérempli qui défile, une `iframe` de même origine avec une zone de texte, une `iframe` d’une autre origine et une `iframe` isolée ;
- U79-A02 : un logo SVG dans un `<object>` et un SVG porteur d’un champ dans un `<embed>` ;
- un formulaire remplacé par une confirmation ;
- une page qui réunit `<object>`, formulaire qui disparaît et `iframe` isolée. Cette recette vérifie le rendu de la prise avec les masques manuels et les champs relevés sur chaque image. Elle ne teste pas l’admission de l’APNG au brouillon.
- U79-B01 (remplace la recette d’U79-A03) : des `iframe` isolées et des champs invisibles, désormais surmasqués et opaques, levés par leurs rectangles ouverts ; une page de champs sous une couche translucide, sans événements de pointeur, transparent sur un bloc bleu, en `display: contents`, tourné, dans une racine fantôme ouverte et dans le document d’une `iframe` accessible, avec une `iframe` agrandie et un champ atteint en défilant, chacune par une capture vérifiée ; une page dont un champ bouge à chaque image (refus `Moving`). Les prises attendent des images encadrées.

L’oracle ne dépend pas du relevé : il compte des pixels par couleur. Aucun pixel des couleurs des champs ne doit rester, et la confirmation comme le logo doivent rester entiers.

```
INSER_TEST_CHROME=/chemin/chrome-headless-shell INSER_PREVIEW_PROOF=/dossier/jetable \
  cargo test --locked -p inser-core --lib backend::preview::recette -- --ignored --test-threads=1
```

La recette avec `INSER_TEST_CHROME` lance le moteur réel et capture les pages témoins. Les tests unitaires sur le double en mémoire utilisent des PNG synthétiques et n’ouvrent aucun navigateur.

## Limites

- Le moteur réel annonce la sélection et les diagnostics, et ne les ouvre qu’après la démonstration de chaque processus (voir « Moteur réel »). Il peut livrer une image à la taille CSS d’une vue annoncée à 200 % : les zones se calculent selon le rapport réel image/vue (`PixelRect::from_css`).
- L’enregistrement est un fichier APNG avec au plus une capture vérifiée par seconde. La relecture permet de parcourir ses images avant l’ajout. L’aperçu du brouillon montre la première.
- Le dépôt du fichier ne garantit pas la lecture d’une animation par le modèle. Vérifier la réception des pièces séparément de la compréhension de leur contenu.
- Le masquage dans les pixels porte sur les zones désignées par l’utilisateur et, depuis US79, sur les champs de saisie relevés image par image. Ce masquage réduit les fuites sans les fermer (voir « Limites connues » des champs). Le reste du contenu visible de la page fait partie de l’image.
- La fiche est en anglais, comme le bloc d’un extrait US07. Les libellés de la vue sont en anglais et en français.
