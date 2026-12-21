# Document interactif · US47

[Spécification](features/parite-agents/008-distance-partage/spec.md#us47) · [Contrat](features/parite-agents/008-distance-partage/contracts/partage.md#us47) · [Recette](features/parite-agents/008-distance-partage/quickstart.md#us47) · [Bibliothèque](bibliotheque-projet.md)

Une réponse du fil peut produire un rapport enregistré dans la bibliothèque du projet. Sous le
message d’origine, **Ouvrir le document · vN** l’affiche à sa place dans le fil. Le document est
lu sans être exécuté. Il ne contient ni HTML, ni script, ni webview, ni adresse réseau.

## Format

Une version porte la pièce `document.json` de type `application/vnd.inser.document+json`.

```json
{ "format": 1, "title": "Rapport", "blocks": [
  { "id": "intro", "type": "text", "text": "…" },
  { "id": "mesures", "type": "table", "title": "Mesures", "columns": ["Site", "Valeur"], "rows": [["Nord", 21.5]] },
  { "id": "temp", "type": "series", "title": "Température", "unit": "°C", "points": [{ "label": "Lundi", "value": 20 }] },
  { "id": "courbe", "type": "image", "piece": "courbe.png", "alt": "Courbe" },
  { "id": "relance", "type": "form", "title": "Relancer", "fields": [{ "id": "site", "kind": "choice", "options": ["Nord"] }],
    "request": { "kind": "tool", "name": "mesure.relancer" } }
] }
```

Les sources et les blocs sont contrôlés avant tout rendu :
- source limitée à 1 Mio (au-delà, elle n’est pas lue) ;
- au plus 200 blocs, 5 000 lignes, 32 colonnes et 2 000 points ;
- 16 champs par formulaire ;
- une image doit être une pièce PNG, JPEG, GIF ou WebP de la même version, de 8 Mio au plus.

Un bloc de type inconnu, mal formé, hors limites ou en double est isolé avec son motif, et le
reste du document reste lisible. Une demande de formulaire ne peut être que `tool`, `file` ou
`publish`. Les autres clés, comme `approved`, `mode` ou `grants`, sont ignorées.

## Lire, filtrer, exporter

- Les valeurs d’une colonne (huit au plus) servent de filtres. Chaque lecteur a ses filtres, son
  bloc courant, son mode, ses brouillons et ses notes pour chaque version. Ces états restent en mémoire tant
  que l’application est ouverte et ne modifient jamais la version.
- **Exporter la vue** produit un texte Markdown qui indique le titre, le numéro, l’identifiant de
  la version, le format du document, le format de l’export (`Export de vue Inser · format 1`) et
  les filtres choisis. Il ne contient que les lignes retenues, sans brouillon de formulaire, sans
  demande ni décision, et sans identifiant de profil. Le fichier est nommé
  `<titre>-v<n>-view.md` (`-vue.md` en français). Une version en repli s’exporte avec son
  diagnostic et son aperçu, sans filtre.
- **Enregistrer l’export…** (*Save export…*) est le seul effet de la vue et seul le lecteur peut
  le déclencher. La vue est figée au clic : lecteur, version, filtres et octets. Le sélecteur
  d’enregistrement standard du système s’ouvre sur Téléchargements, avec un nom sûr. L’écriture
  n’a lieu qu’après le choix d’un emplacement, et seulement si les filtres n’ont pas changé
  entre-temps. Sinon : « La vue a changé depuis la demande. Rien n’a été écrit ; enregistre à
  nouveau. » Changer la langue de l’interface ne change pas la vue. Le fichier écrit est
  toujours nouveau (`0600`) : un fichier, un dossier ou un lien déjà présent à ce nom n’est
  jamais écrasé. Le chemin doit être absolu, sans `.` ni `..`. L’export est limité à 4 Mio.
  L’écriture passe par un temporaire voisin et un lien sans remplacement : une interruption ne
  laisse rien. Inser ne réessaie jamais seul.
- Si le sélecteur n’est pas disponible, Inser annonce le chemin complet dans le dossier
  d’exports privé du profil, `<données>/exports/<profil>/` (`0700`), et attend **Enregistrer
  ici**. **Annuler** ou Échap n’écrivent rien, pas même le dossier. Un nom déjà pris reçoit un
  suffixe (`-2`, `-3`…) dès l’annonce. Le dossier d’un profil ne reçoit jamais la vue d’un autre
  lecteur. Le document n’impose jamais de chemin ni de nom.
- **Annotations.** L’icône crayon en coin de chaque bloc (*Add note* / *Ajouter une note*, puis
  *Edit note* / *Modifier la note*) ouvre une note privée sur ce bloc : 2 000 caractères au plus,
  sans caractère de contrôle. Une note vide retire la note. **Enregistrer la note** ou Entrée la
  garde dans l’état du lecteur pour cette version, **Annuler** ou Échap l’abandonne. Une note
  n’est visible que par son lecteur. Elle ne modifie ni la version, ni la bibliothèque, ni la
  vue exportée, et n’apparaît dans aucun export. La vue statique la montre à part, sous
  « Tes notes privées (non exportées) ». Une version incompatible ou un rendu impossible laisse
  intactes les notes des versions précédentes.
- **Vue statique** affiche tout le contenu sous forme de texte. Une version d’un format inconnu,
  trop volumineuse ou abîmée s’ouvre directement dans ce repli, avec son diagnostic. Les versions
  précédentes et les états des lecteurs restent intacts.
- Clavier : ↑ ↓ Début Fin pour passer d’un bloc à l’autre, Entrée pour préparer la demande d’un
  formulaire, Échap pour la refuser ou annuler l’enregistrement annoncé, N pour annoter le bloc
  courant. En vue statique ou en repli, ↑ ↓ Page↑ Page↓ Début Fin font défiler le texte. Tab
  parcourt les filtres, les options, les notes, le mode, l’export, l’enregistrement et la
  décision.

## Demandes d’action

Un formulaire peut seulement préparer une demande. **Refuser** n’a aucun effet : la décision
reste dans l’état privé du lecteur et la même demande ne revient pas. **Envoyer comme message**
transforme la demande en message ordinaire pour la session. L’outil, l’accès ou la publication
passent ensuite par les autorisations habituelles de cette session. Le document n’obtient aucun
droit, aucun outil et aucun accès en écriture à la bibliothèque.

## Interfaces

| Module | Rôle |
|---|---|
| `inser_agents::review::tabs::document` | Format, validation, état du lecteur, demandes, export versionné (`VIEW_EXPORT_FORMAT`), `SaveRequest`, texte statique |
| `inser_agents::review::files::document` | Lecture seule via `LibrarySession` : `open_version`, `links_for_thread`, `ReaderBook` ; enregistrement : `prepare_save`, `confirm_save`, `private_destination`, `write_export`, `default_exports_root` |
| `inser_core::store::document_export` | Écriture seule : `save_new`, `save_private`, `propose_in`, `safe_file_name`, `profile_exports_dir`, bornes |
| `inser_agents_ui::review::files_tab::document::DocumentView` | Rendu GPUI, clavier, export, « Enregistrer l’export… », repli |
| `inser_agents_ui::thread::timeline::document::ThreadDocuments` | Liens sous le message d’origine, ouverture dans le fil |

**Raccord.** Le fil ne propose rien tant que la bibliothèque de la session n’y est pas attachée.
La fiche qui tient une `LibrarySession` prête l’attache avec
`ThreadDocuments::global(cx).update(cx, |d, cx| d.attach(task_id, session, cx))` et la détache par
`detach` quand le projet ou le profil change. Les demandes transmises sortent en
`ThreadDocumentsEvent::Handoff { task_id, handoff }` et doivent être placées dans le compositeur
de la session. Ce branchement reste à faire. Une vue ouverte depuis le fil reçoit
`default_exports_root()` comme racine du dossier d’exports privé. `DocumentView::set_exports_root`
permet de la remplacer ; sans racine, aucun repli n’est proposé.

## Recette

Les tests portent les préfixes `us47_` et `document_export` :

```sh
cargo test --locked --offline -p inser-core --lib document_export
cargo test --locked --offline -p inser-agents --lib us47
cargo test --locked --offline -p inser-agents-ui --lib us47
```

La fixture synthétique est
`crates/inser-agents/src/review/files/document/rapport-recette.json`. Elle contient un tableau,
une série, une image, deux formulaires et un bloc inconnu. Une version 2 au format incompatible
et une réponse sans document l’accompagnent. Pour le binaire isolé, appeler
`inser_agents_ui::thread::timeline::document::install_fixture(cx)` avec
`INSER_DOCUMENT_FIXTURE=<dossier neuf>`. La fonction prépare la bibliothèque jetable, l’attache à
la session `INSER_DOCUMENT_FIXTURE_TASK` et au message `INSER_DOCUMENT_FIXTURE_MESSAGE`
(par défaut `desk-recette-us47` / `m-rapport`), puis ouvre trois fenêtres : le rapport pour
chacun des deux lecteurs et la version 2 en repli. Un dossier existant et non vide est refusé.
Dans ces fenêtres, le repli de « Enregistrer l’export… » vise `INSER_DOCUMENT_FIXTURE/exports/<profil>/`,
jamais le dossier de données réel. Pour les captures, filtrer différemment dans les deux
fenêtres, puis cliquer **Enregistrer l’export…** et choisir un dossier jetable dans le sélecteur.
Annoter un bloc dans la fenêtre du premier lecteur (crayon ou N), vérifier que l’autre fenêtre
ne la montre pas, puis passer en **Vue statique** et faire défiler au clavier.
Le bandeau « dossier d’exports privé » n’apparaît que si le sélecteur n’est pas disponible. Les
tests GPUI le montrent en simulant cette réponse (`SaveChoice::Unavailable`).
